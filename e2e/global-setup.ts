import { startServices } from "./fixtures/services";

/** Start services and persist their pids for teardown. */
export default async function globalSetup(): Promise<void> {
  await startServices();
}
