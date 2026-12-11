// Benchmark the shipped media services with disposable project and dialog roots.
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import { mkdir, stat } from 'node:fs/promises';
import { randomUUID } from 'node:crypto';
import { performance } from 'node:perf_hooks';
import { join, resolve } from 'node:path';
import { createInterface } from 'node:readline';

const [inputRoot, outputRoot] = process.argv.slice(2).map(path => resolve(path));
const app = '/Applications/WordCut.app/Contents/Resources';
const { createServices } = createRequire(import.meta.url)(join(app, 'local-engine/native-services.cjs'));
const data = join(outputRoot, 'product-data');
await mkdir(data);
let input, output;
const service = createServices(join(app, 'NativeResources'), {
  dataRoot: data, libraryRoot: join(data, 'Projects'), workingAudioRoot: join(data, 'WorkingAudio'),
  waveformCacheRoot: join(data, 'Waveforms'), loudnessRoot: join(data, 'Loudness'),
  dialogs: {
    showOpenDialog: async () => ({ canceled: false, filePaths: [input] }),
    showSaveDialog: async () => ({ canceled: false, filePath: output }),
  },
});

async function register(name) {
  input = join(inputRoot, name);
  const info = await service.invoke('media:choose', []);
  const result = await service.invoke('media:register-path', [input, info.size, info.mtime]);
  assert(result.ok, JSON.stringify(result));
  return result.mediaId;
}

try {
  const video = await register('test-1080p.mp4');
  const audio = await register('test-audio.wav');
  console.log(JSON.stringify({ state: 'ready' }));
  for await (const line of createInterface({ input: process.stdin })) {
    const { kind, tag } = JSON.parse(line);
    assert(['video', 'wave-mp3', 'video-mp3'].includes(kind) && /^[a-z0-9-]+$/.test(tag));
    const isVideo = kind === 'video';
    const format = isVideo ? 'mp4' : 'mp3';
    const mediaId = kind === 'wave-mp3' ? audio : video;
    const slice = { mediaId, start: 0, end: 300, at: 0 };
    const mix = [{ ...slice, trackId: 'track-a' }];
    const keepRanges = [{ start: 0, end: 300, silence: true }];
    const spec = isVideo ?
      { kind: 'video', keepRanges, editedDuration: 300, options: { format, resolution: '1080', withAudio: true },
        composition: { fps: 30, quality: 8, ratio: '16:9', resolution: 1080,
          parts: [{ ...slice, duration: 300, order: 0, video: { x: 0, y: 0, scale: 1, rotation: 0 } }], audio: mix } } :
      { kind: 'audio', mix, keepRanges, editedDuration: 300, startTime: 0, options: { format } };
    output = join(outputRoot, tag + '.' + format);
    const start = performance.now();
    const rendered = await service.invoke('export:render', [randomUUID(), mediaId, spec]);
    const done = performance.now();
    assert(rendered.ok, JSON.stringify(rendered));
    const save = await service.invoke('export:save', [rendered.outputId, 'result.' + format, 'Save benchmark']);
    const end = performance.now();
    assert(save.ok, JSON.stringify(save));
    console.log(JSON.stringify({ state: 'complete', kind, tag, output,
      seconds: (end - start) / 1000, render_seconds: (done - start) / 1000, bytes: (await stat(output)).size,
      hardware_decode: rendered.hardwareDecode, hardware_encode: rendered.hardwareEncode,
      timings: rendered.timings, fallback: rendered.fallback, spec }));
  }
} finally {
  await service.close();
}
