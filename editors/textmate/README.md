# Smith TextMate Grammar

`smith.tmLanguage.json` provides a TextMate grammar (`scopeName: "source.smith"`) for highlighting `.smith` files in VS Code, Cursor, Shiki, `github.dev`, and future `github-linguist/linguist` integration.

Licensed under `MIT OR Apache-2.0`.

## VS Code / Cursor

Create a minimal local extension in `~/.vscode/extensions/smith-lang/` (or `~/.cursor/extensions/smith-lang/`) containing `package.json`, `language-configuration.json`, and `smith.tmLanguage.json`:

```json
{
  "name": "smith-lang",
  "displayName": "Smith",
  "version": "0.1.0",
  "engines": { "vscode": "^1.80.0" },
  "contributes": {
    "languages": [
      {
        "id": "smith",
        "aliases": ["Smith", "smith"],
        "extensions": [".smith"]
      }
    ],
    "grammars": [
      {
        "language": "smith",
        "scopeName": "source.smith",
        "path": "./smith.tmLanguage.json"
      }
    ]
  }
}
```

Copy `smith.tmLanguage.json` into that directory and reload the editor window.

## Shiki (docs / static sites)

Load `smith.tmLanguage.json` as a custom language in Shiki:

```ts
import fs from "node:fs";
import { createHighlighter } from "shiki";

const smithGrammar = JSON.parse(
  fs.readFileSync("editors/textmate/smith.tmLanguage.json", "utf8"),
);

const highlighter = await createHighlighter({
  themes: ["github-dark"],
  langs: [smithGrammar],
});
```

## GitHub (`github.dev` / Linguist)

`smith.tmLanguage.json` uses the standard `source.smith` scope name and permissive `MIT OR Apache-2.0` licensing required for submission to [`github-linguist/linguist`](https://github.com/github-linguist/linguist).
