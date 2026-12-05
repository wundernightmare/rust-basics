# e2e

Playwright API tests for the Rust services; no browser is used.

The harness spawns release binaries, waits for health or readiness, and stops
them with SIGTERM. Pids are persisted to `.e2e-state.json`. The default suite
covers ping and heartbeat. `E2E_WITH_DEPS=1` adds tasks and consumer, whose
readiness requires Valkey and Kafka from `just infra-up`.

## Run

```sh
just e2e-install     # install Playwright dependencies once
just e2e             # build and test ping + heartbeat
just e2e-deps        # build and test all services with dependencies
just e2e-filter ping
just e2e-report
```

To target an existing stack, override `PING_URL`, `HEARTBEAT_URL`, `TASKS_URL`,
and `CONSUMER_URL`. Tests cover service endpoints, metrics, tasks CRUD and error
responses, and event consumption. Fast prechecks are tagged `@smoke`.
