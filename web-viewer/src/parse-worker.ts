// The worker that runs the grammar's wasm parser. The page sends the address
// of the wasm wrapper's module, then the compiled wasm module, and then the
// inputs to parse.
import { serveParser, type WasmParse } from "@iguana-parser/web-ui/wasm-backend";

serveParser(self, async (parserUrl, module) => {
  // The @vite-ignore keeps Vite from trying to resolve the module at build
  // time.
  const wasm = await import(/* @vite-ignore */ parserUrl);
  await wasm.default({ module_or_path: module });
  return wasm.parse as WasmParse;
});
