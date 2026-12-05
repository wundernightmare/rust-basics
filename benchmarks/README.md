# Benchmarks

k6 load tests for ping and tasks. `run-k6.sh` builds and manages ping;
`run-k6-tasks.sh` does the same for tasks and requires Valkey and Kafka from
`just infra-up`. Reports are written to the gitignored `results/` directory.

## Ping profiles

| Profile | Shape | Recipe |
| --- | --- | --- |
| `smoke` | 50 VUs × 30s | `just bench-smoke` |
| `load` | ramp 0→500 VUs | `just bench-load` |
| `stress` | ramp 0→2000 VUs | `just bench-stress` |
| `soak` | 500 VUs × 30m | `just bench-soak` |
| `peak` | 25k req/s × 1m | `just bench-peak` |

Ping fails when error rates reach 1% or p95 latency reaches 50 ms.

## Tasks profiles

`just bench-tasks <smoke|load|stress|soak>` creates and reads tasks with lower
concurrency because every iteration uses Valkey and Kafka. Smoke uses 20 VUs,
load ramps to 200, stress to 800, and soak holds 200 for 30 minutes. Error-rate
limits are 1% and the p95 latency limit is 250 ms.

To run against an existing service, set `BASE_URL` and `SCENARIO` when invoking
the corresponding k6 script directly.
