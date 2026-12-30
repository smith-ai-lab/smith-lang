# tree-sitter-smith

Tree-sitter grammar and editor queries (`highlights.scm`, `indents.scm`, `folds.scm`) for the [Smith](https://github.com/smith-ai-lab/smith-lang) programming language.

Licensed under `MIT OR Apache-2.0`.

## Building and testing

Install [`tree-sitter-cli`](https://tree-sitter.github.io/tree-sitter/creating-parsers/1-getting-started.html) and run:

```sh
tree-sitter generate
tree-sitter test
```

To verify against the Smith standard library and examples:

```sh
tree-sitter parse --quiet ../../std/*.smith ../../std/*/*.smith ../../examples/*/*.smith
```

## Editor setup

### Neovim (`nvim-treesitter`)

Register the parser and point `queries/smith/` at `queries/` from this directory:

```lua
vim.filetype.add({
  extension = {
    smith = "smith",
  },
})

local parser_config = require("nvim-treesitter.parsers").get_parser_configs()
parser_config.smith = {
  install_info = {
    url = "/path/to/smith-lang/editors/tree-sitter-smith",
    files = { "src/parser.c" },
    generate_requires_npm = false,
    requires_generate_from_grammar = true,
  },
  filetype = "smith",
}
```

Then run `:TSInstall smith` and copy (or symlink) `queries/*.scm` into `~/.config/nvim/queries/smith/`.

### Helix

Add to `~/.config/helix/languages.toml`:

```toml
[[language]]
name = "smith"
scope = "source.smith"
injection-regex = "smith"
file-types = ["smith"]
comment-token = "//"
indent = { tab-width = 2, unit = "  " }

[[grammar]]
name = "smith"
source = { git = "https://github.com/smith-ai-lab/smith-lang", rev = "main", subpath = "editors/tree-sitter-smith" }
```

Copy `queries/*.scm` into `~/.config/helix/runtime/queries/smith/`, then run `hx --grammar fetch && hx --grammar build`.

### Zed

In a Zed language extension (`languages/smith/config.toml`):

```toml
name = "Smith"
grammar = "smith"
path_suffixes = ["smith"]
line_comments = ["// "]
```

Point `extension.toml` at `editors/tree-sitter-smith` as the grammar path and copy `queries/highlights.scm`, `queries/indents.scm`, and `queries/folds.scm` into `languages/smith/`.

### Emacs (`treesit`)

```elisp
(add-to-list 'treesit-language-source-alist
             '(smith "https://github.com/smith-ai-lab/smith-lang" "main" "editors/tree-sitter-smith/src"))
```

Run `M-x treesit-install-language-grammar RET smith RET` (after generating `src/parser.c` locally or pointing at a release containing `src/parser.c`).
