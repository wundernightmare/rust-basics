import * as path from "node:path";

import { defineConfig } from "@playwright/test";

import { PING_URL } from "./helpers/env";

/** Drive spawned Rust binaries through APIRequestContext without a browser. */
export default defineConfig({
  testDir: "./tests",
  fullyParallel: false, // services are shared singletons on fixed ports
  forbidOnly: !!process.env["CI"],
  retries: process.env["CI"] ? 1 : 0,
  workers: 1,
  reporter: [["list"], ["html", { outputFolder: "playwright-report", open: "never" }]],

  use: {
    baseURL: PING_URL,
    extraHTTPHeaders: { Accept: "application/json" },
    actionTimeout: 10_000,
  },

  projects: [{ name: "api" }],

  globalSetup: path.resolve(__dirname, "global-setup.ts"),
  globalTeardown: path.resolve(__dirname, "global-teardown.ts"),

  timeout: 30_000,
  expect: { timeout: 10_000 },
  outputDir: "test-results",
});
