/** Small independent organization client for the authenticated public TOM socket. */
import { createConnection } from "node:net";
import { once } from "node:events";
import { readFile } from "node:fs/promises";

type Request = Record<string, unknown>;
const [socket, keyFile, step] = process.argv.slice(2);
const token = process.env.TOM_SDK_TOKEN;
if (!socket || !keyFile || !token) throw new Error("socket, Rust receipt and token required");
const source = JSON.parse(await readFile(keyFile, "utf8")).s24.object as string;
const LIMIT = 4 * 1024 * 1024;

class CommandError extends Error {
  readonly code: string;
  constructor(code: string, error: string) {
    super(error);
    this.code = code;
  }
}

async function call(op: string, fields: Request = {}) {
  const client = createConnection(socket);
  client.setTimeout(10_000, () => client.destroy(new Error("timeout")));
  await once(client, "connect");
  client.write(JSON.stringify({ protocol: "1", token, request: { op, ...fields } }) + "\n");
  const chunks: Buffer[] = [];
  let total = 0;
  for await (const chunk of client) {
    total += chunk.length;
    if (total > LIMIT) throw new Error("reply budget");
    chunks.push(chunk);
    if (chunk.includes(10)) {
      client.end();
      break;
    }
  }
  const reply = JSON.parse(Buffer.concat(chunks).toString("utf8"));
  if (!reply.ok) throw new CommandError(reply.code, reply.error);
  return reply.result;
}

const revision = async () => (await call("revision")).revision;
async function ordinary(edits: Request[]) {
  return call("edit", { expected: await revision(), edits });
}
const placement = (rank: number) => ({
  object: source,
  domain: "layout",
  source: { AudioSamples: { start: 0, end: 48000 } },
  position: { Order: rank },
});
function gain(id: string, num: string, den: string) {
  return { SetPlacementSettings: { id, settings: { computation: null, parameters: {
    gain: { Rational: [num, den] },
  } } } };
}
async function scope(scope: string, action: string, edits: Request[]) {
  return call("general_action", { expected: await revision(), label: { scope, action }, edits });
}
const settings = async (id: string) => (await call("general_instance", { id })).settings?.parameters?.gain?.Rational;
function equal(a: unknown, b: unknown) {
  if (JSON.stringify(a) !== JSON.stringify(b)) throw new Error(JSON.stringify({ a, b }));
}
async function error(code: string, request: () => Promise<unknown>) {
  try {
    await request();
  } catch (e) {
    if (e instanceof CommandError && e.code === code) return;
    throw e;
  }
  throw new Error(`expected response ${code}`);
}

if (step === "setup") {
  await ordinary([
    { CreateDomain: { id: "layout", domain: "Document" } },
    { CreatePlacement: { id: "a", spec: placement(0) } },
    { CreatePlacement: { id: "b", spec: placement(1) } },
    { CreatePlacement: { id: "c", spec: placement(2) } },
  ]);
  const a = (await call("general_instance", { id: "a" })).spec;
  a.position.Order = "9007199254740993";
  await scope("a-editor", "move-and-gain", [
    { ChangePlacement: { id: "a", spec: a } }, gain("a", "1", "2"),
  ]);
  equal((await call("general_instance", { id: "a" })).spec.position.Order, "9007199254740993");
  equal(await settings("a"), ["1", "2"]);
  equal(await settings("b"), undefined);
  await call("save");
} else if (step === "undo") {
  await call("general_undo", { scope: "a-editor", expected: await revision() });
  equal((await call("general_instance", { id: "a" })).spec.position.Order, "0");
  equal(await settings("a"), undefined);
  equal(await settings("b"), ["3", "4"]);
  await call("save");
} else if (step === "conflict") {
  await call("general_redo", { scope: "a-editor", expected: await revision() });
  equal(await settings("a"), ["1", "2"]);
  const before = await revision();
  await error("history_conflict", () => scope("a-editor", "atomic-failure", [
    gain("a", "1", "3"), gain("absent", "1", "4"),
  ]));
  equal(await revision(), before);
  equal(await settings("a"), ["1", "2"]);
  await error("failed", () => scope("a-editor", "rolled-back-stage", [
    gain("a", "1", "3"), { SetPlacementSettings: { id:"c", settings: {
      computation:source, parameters:{} },
    } },
  ]));
  equal(await revision(), before);
  equal(await settings("a"), ["1", "2"]);

  await scope("b-editor", "write-shared", [gain("a", "2", "3")]);
  const shared = await revision();
  await error("history_conflict", () => call("general_undo", { scope: "a-editor", expected: shared }));
  equal(await settings("a"), ["2", "3"]);
  await ordinary([{ RemovePlacement: { id: "b" } }]);
  const deleted = await revision();
  await error("history_conflict", () => call("general_undo", { scope: "python-editor", expected: deleted }));
  await call("undo", { expected: deleted });
  equal(await settings("b"), ["3", "4"]);
  await call("redo", { expected: await revision() });
  await error("failed", () => call("general_instance", { id: "b" }));
  await call("undo", { expected: await revision() });
  equal(await settings("b"), ["3", "4"]);
  await call("general_undo", { scope: "b-editor", expected: await revision() });
  equal(await settings("a"), ["1", "2"]);
  await scope("b-editor", "new-branch", [gain("c", "7", "8")]);
  await error("no_history", async () => call("general_redo", { scope: "b-editor", expected: await revision() }));
  await call("save");
} else {
  throw new Error("expected setup, undo or conflict");
}
console.log(JSON.stringify({ checked: step, revision: await revision() }));
