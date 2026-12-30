; Comments
(comment) @comment

; Keywords
[
  "use"
  "as"
] @keyword.import

[
  "fn"
] @keyword.function

[
  "struct"
  "enum"
  "trait"
  "effect"
  "effects"
  "impl"
  "type"
  "derive"
  "without"
] @keyword.type

[
  "if"
  "else"
  "match"
] @keyword.conditional

[
  "for"
  "loop"
  "in"
] @keyword.repeat

(break_expression) @keyword.repeat

[
  "return"
] @keyword.return

[
  "and"
  "or"
  "not"
  "is"
] @keyword.operator

[
  "mut"
  "take"
  "out"
  "with"
  "try"
  "requires"
  "ensures"
  "decreases"
  "invariant"
  "code"
] @keyword

(visibility) @keyword.modifier
(param_modifier) @keyword.modifier

; Built-in / primitive types
((named_type
  name: (identifier) @type.builtin)
  (#match? @type.builtin "^(bool|str|i8|i16|i32|i64|u8|u16|u32|u64|f32|f64|Int|Nat|Pos|Byte|Float|Flow|Option|Result|List|Slice|Map|Set|Code)$"))

; Types & effects
(struct_definition name: (identifier) @type.definition)
(enum_definition name: (identifier) @type.definition)
(type_alias_definition name: (identifier) @type.definition)
(trait_definition name: (identifier) @type.definition)
(effect_definition name: (identifier) @type.definition)
(effect_group_definition name: (identifier) @type.definition)

(named_type
  module: (identifier) @module
  name: (identifier) @type)
(named_type
  name: (identifier) @type)

(effect_name
  module: (identifier) @module
  name: (identifier) @type)
(effect_name
  name: (identifier) @type)

(generic_parameter
  name: (identifier) @type.parameter)

(derive_declaration
  trait: (effect_name name: (identifier) @type)
  target: (effect_name name: (identifier) @type))
(without_declaration
  trait: (effect_name name: (identifier) @type)
  target: (effect_name name: (identifier) @type))

; Modules & imports
(use_path (identifier) @module)
(use_declaration alias: (identifier) @module)
(use_name name: (identifier) @variable)
(use_name alias: (identifier) @variable)

; Functions
(function_signature
  name: (identifier) @function)

(call_expression
  function: (identifier) @function.call)
(call_expression
  function: (field_expression
    field: (case_name (identifier) @function.method.call)))
(call_expression
  function: (index_expression
    object: (identifier) @function.call))

; Enum variants & cases
(enum_variant
  name: (case_name) @constant)
(case_expression
  variant: (case_name) @constant)
(case_pattern
  type: (identifier) @type)
(case_pattern
  variant: (case_name) @constant)

; Fields & parameters
(struct_field
  name: (identifier) @property)
(field_expression
  field: (case_name (identifier) @property))
(argument
  name: (identifier) @variable.parameter)
(parameter
  pattern: (identifier) @variable.parameter)
(lambda_parameter
  pattern: (identifier) @variable.parameter)

; Wildcards
(wildcard) @variable.builtin

; Literals
(number_literal) @number
(negative_literal) @number
(char_literal) @character
(boolean_literal) @boolean
(string_literal) @string
(raw_string_literal) @string
(escape_sequence) @string.escape

; String interpolation
(string_interpolation
  "{" @punctuation.special
  "}" @punctuation.special)

; Operators
[
  "|>"
  "??"
  ".."
  "->"
  "="
  "+="
  "-="
  "*="
  "/="
  "=="
  "!="
  "<"
  "<="
  ">"
  ">="
  "+"
  "-"
  "*"
  "/"
  "%"
  "@"
  "^"
] @operator

; Punctuation
[
  "("
  ")"
  "["
  "]"
  "{"
  "}"
] @punctuation.bracket

[
  ","
  ":"
  ";"
  "."
] @punctuation.delimiter
