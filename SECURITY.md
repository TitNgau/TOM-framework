# Security

## Reporting

Use [Report a vulnerability](https://github.com/TitNgau/TOM-framework/security/advisories/new) to contact the maintainers through GitHub Private Vulnerability Reporting. You can also find the form under **Security → Advisories**. Keep vulnerability details, credentials and private material out of public issues and pull requests.

For a private report, include the affected version, platform, enabled features, the smallest reproduction and impact. Include any data or executable only when you have permission to share it.

## Trust boundaries

- The Python client uses a local Unix socket and role-scoped tokens. Protect the socket directory and its tokens. The default workflows keep state, services and output local.
- Media inputs use an explicit Provider and resource binding. Imported descriptions can contain text, opaque extension data and resource hints. These values carry data until an application explicitly resolves and registers a compatible resource or executable capability.
- Code Visual components, model runtimes and native plug-ins run only in the trust context explicitly chosen by their host. Process separation, timeouts, cancellation paths and resource budgets limit selected failure modes. They provide no general guarantee of containment for hostile code or native libraries.
- Physical output requires a selected endpoint, an explicit grant and the permitted sample peak. Tests and quick-start examples use file or in-memory endpoints. Any optional physical run requires the operator's permission and controlled output conditions.
- Treat third-party files, adapters and dependencies as code or data crossing a trust boundary. The [SDK](docs/2.0/api.md) and [extension contracts](docs/1.0/trust.md) describe the checks each caller can rely on.
