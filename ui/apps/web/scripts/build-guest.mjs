// Bundles `guest/` into the two scripts the desktop shell adds to every page of the in-app browser.
// The output is committed, so building the app needs no extra step: run this after editing guest/.
import { fileURLToPath } from "node:url";
import { build } from "esbuild";

const at = (path) => fileURLToPath(new URL(path, import.meta.url));

await build({
  entryPoints: { isolated: at("../guest/isolated.ts"), page: at("../guest/page.ts") },
  outdir: at("../../../../app/src/preview"),
  bundle: true,
  format: "iife",
  target: "safari16.4",
  minify: true,
  legalComments: "none",
  logLevel: "warning",
});
