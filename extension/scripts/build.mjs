#!/usr/bin/env node
/**
 * Bundles the extension with esbuild.
 *
 * - Production build: TypeScript entrypoints are bundled into `dist/` together
 *   with the static assets from `public/`. Load `dist/` as an unpacked extension.
 * - `--tests`: test sources are compiled to `dist/tests` for `node --test`.
 */

import { build } from "esbuild";
import { cp, mkdir, rm } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const dist = join(root, "dist");
const tests = process.argv.includes("--tests");

const common = {
  bundle: true,
  format: "esm",
  target: "chrome116",
  platform: "browser",
  sourcemap: false,
  logLevel: "info",
};

if (tests) {
  await mkdir(join(dist, "tests"), { recursive: true });
  await build({
    ...common,
    platform: "node",
    external: ["node:*"],
    entryPoints: [
      join(root, "tests/store.test.ts"),
      join(root, "tests/protocol.test.ts"),
      join(root, "tests/connection.test.ts"),
    ],
    outdir: join(dist, "tests"),
    outExtension: { ".js": ".test.js" },
  });
} else {
  await rm(dist, { recursive: true, force: true });
  await mkdir(dist, { recursive: true });
  await build({
    ...common,
    entryPoints: [
      join(root, "src/background.ts"),
      join(root, "src/content.ts"),
      join(root, "src/popup.ts"),
    ],
    outdir: dist,
  });
  await cp(join(root, "public"), dist, { recursive: true });
}
