/** Override service URLs to target an existing stack. */
export const PING_URL = process.env["PING_URL"] ?? "http://localhost:8080";
export const HEARTBEAT_URL = process.env["HEARTBEAT_URL"] ?? "http://localhost:8081";

// tasks + consumer are only spawned when E2E_WITH_DEPS=1 (Valkey + Kafka
// required — `just infra-up`); tasks.spec.ts skips itself otherwise.
export const TASKS_URL = process.env["TASKS_URL"] ?? "http://localhost:8082";
export const CONSUMER_URL = process.env["CONSUMER_URL"] ?? "http://localhost:8083";

export const PING_ADMIN_URL = process.env["PING_ADMIN_URL"] ?? "http://localhost:28091";
export const HEARTBEAT_ADMIN_URL = process.env["HEARTBEAT_ADMIN_URL"] ?? "http://localhost:28092";
export const TASKS_ADMIN_URL = process.env["TASKS_ADMIN_URL"] ?? "http://localhost:28093";
export const CONSUMER_ADMIN_URL = process.env["CONSUMER_ADMIN_URL"] ?? "http://localhost:28094";
export const WITH_DEPS = process.env["E2E_WITH_DEPS"] === "1";
