# RustFS focused topology

- Runtime: Podman 4.9.3
- Image reference: rustfs/rustfs@sha256:1803faef57627e2d9c2e7d89d655d712ddded5389040054987163043fecb6a3c
- Container name: quervant-perf07d-ev-20261201T032218Z-3315019
- Container ID: 127992b0974b46a69a19f02834f53d2c6e3fc355adc4a5ba4894db4e7b918193
- Image ID: f6b22807f10db2aee80b8a9ed1e36bd12c2fba25ac2d98dc3b0332a23f1a5c4d
- Endpoint: http://127.0.0.1:19007
- Region: us-east-1
- Bucket: quervant-perf07d-ev-1796095338-3315019
- Credentials: disposable quervanttest / quervantsecret (existing CI test credentials).
- Health: GET /health returned success on probe 1.
- Tested rows: rustfs-d and rustfs-regression, exact cargo argv with environment supplied by the process.
- Cleanup: task-owned container stopped and removed successfully; no foreign container touched.
- A prior attempt with an invalid uppercase bucket name failed before bucket creation; it remains in task-owned target diagnostics and is not acceptance evidence.
