# @iguana-parser/web-ui

`@iguana-parser/web-ui` contains the shared Svelte components and TypeScript
interfaces used by Iguana's web frontends. `ParseView` presents a parse tree as
a collapsible tree, a graph, and an interactive s-expression. `DesignView`
provides the Monaco-based Iggy editor used by Terrarium.

The components reach parser and language-server functions through backend
interfaces rather than host APIs. `WasmBackend` runs a WebAssembly parser in a
worker.
Terrarium supplies Tauri-backed implementations of the same interfaces.

## What the package exports

- **Parser UI.** `ParseView`, `InputEditor`, and `NonterminalPicker` provide the
  parser input and parse-tree views.
- **Grammar UI.** `DesignView` provides grammar editing and navigation.
- **Parser backends.** `ParserBackend`, `ParseSummary`, `ParseTreeResult`, and
  `WasmBackend` define and implement parser access.
- **Parse worker.** The `@iguana-parser/web-ui/wasm-backend` export provides
  `serveParser` without importing the Svelte components. A host that uses
  `WasmBackend` supplies the worker script, which calls `serveParser` with a
  function that loads the wasm wrapper and initializes it with a compiled wasm
  module. The host passes the worker and a promise of the compiled module to
  `WasmBackend.load`.
- **Language backend.** `LspBackend` and its result types define grammar
  analysis.
- **Graph API.** The `@iguana-parser/web-ui/graph` export provides the plain
  TypeScript parse-tree graph helpers without importing the Svelte components.

## Workspace integration

The repository's npm workspace consumes the package as source, so the package
has no separate build step. A host provides the peer dependencies. A host that
mounts `DesignView` or passes `InputEditor` to `ParseView` also configures
Monaco's worker before mounting them. `ParseView` loads Cytoscape when its Graph
tab is first shown and registers the `tidytree` layout then. A host that calls
`createGraph` with the tree layout registers the layout itself.

Install dependencies at the repository root. Run the package check while
iterating, then check every npm workspace because Terrarium, the web viewer,
and the tree widget consume this package directly:

```sh
npm run check --workspace web-ui
npm run check
```

Before changing a shared component, identify its class bindings, event
handlers, and conditional behavior in every consumer. Keep Tauri-specific code
in `terrarium/src/lib/`. Put a component or helper in this package when a
browser application also needs it.

## License

Licensed under either the
[MIT License](https://github.com/iguana-parser/iguana-rs/blob/main/LICENSE-MIT)
or the
[Apache License, Version 2.0](https://github.com/iguana-parser/iguana-rs/blob/main/LICENSE-APACHE),
at your option.
