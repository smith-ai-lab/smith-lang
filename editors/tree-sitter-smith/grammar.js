/**
 * @file Tree-sitter grammar for the Smith programming language
 * @author Smith contributors
 * @license MIT OR Apache-2.0
 */

/// <reference types="tree-sitter-cli/dsl" />
// @ts-check

const PREC = {
  FALLBACK: 1,
  PIPE: 2,
  OR: 3,
  AND: 4,
  NOT: 5,
  COMPARE: 6,
  RANGE: 7,
  ADD: 8,
  MUL: 9,
  UNARY: 10,
  POWER: 11,
  POSTFIX: 12,
  TYPE_FN: 1,
  TYPE_STMT: 2,
};

/**
 * Creates a rule to match one or more occurrences of `rule` separated by `sep`,
 * with an optional trailing separator.
 *
 * @param {RuleOrLiteral} rule
 * @param {string} sep
 */
function sep1Trailing(rule, sep) {
  return seq(rule, repeat(seq(sep, rule)), optional(sep));
}

/**
 * Creates a rule to match zero or more occurrences of `rule` separated by `sep`,
 * with an optional trailing separator.
 *
 * @param {RuleOrLiteral} rule
 * @param {string} sep
 */
function sepTrailing(rule, sep) {
  return optional(sep1Trailing(rule, sep));
}

/**
 * Creates a rule to match one or more occurrences of `rule` separated by `sep`.
 *
 * @param {RuleOrLiteral} rule
 * @param {string} sep
 */
function sep1(rule, sep) {
  return seq(rule, repeat(seq(sep, rule)));
}

module.exports = grammar({
  name: 'smith',

  extras: $ => [
    /\s/,
    $.comment,
  ],

  word: $ => $.identifier,

  conflicts: $ => [
    [$._expression, $.tuple_pattern],
    [$._expression, $.lambda_parameter],
    [$._expression, $.bind_pattern],
    [$._expression, $.array_pattern],
    [$._expression, $.case_pattern],
    [$._expression, $.named_type],
    [$._expression, $.range_bound],
    [$._expression, $.range_index],
    [$._expression, $.statement_type],
    [$._expression, $._type_argument],
    [$._expression, $.generic_parameter],
    [$._expression, $.code_expression],
    [$.array_pattern, $.array_literal],
    [$.array_literal, $.array_type],
    [$.lambda_parameter, $.named_type],
    [$.lambda_parameter, $.function_type_parameter],
    [$.code_pattern, $._ident],
    [$.tuple_match_pattern, $.unit_literal],
    [$.tuple_match_pattern, $.tuple_expression],
    [$.tuple_match_pattern, $.parenthesized_expression],
    [$.unit_literal, $.unit_type],
    [$.tuple_expression, $.tuple_type],
    [$.parenthesized_expression, $.tuple_type],
    [$._primary_expression, $.negative_literal],
    [$.param_modifier, $.mut_pattern],
    [$.bind_pattern, $.mut_pattern],
    [$.bind_pattern, $._pattern],
    [$.bind_pattern, $._pattern, $._primary_expression],
    [$.bind_pattern, $._primary_expression, $.named_type],
    [$._primary_expression, $.named_type, $.range_bound],
    [$._primary_expression, $.range_bound],
    [$._primary_expression, $.named_type],
    [$._primary_expression, $.bind_pattern],
    [$._primary_expression, $.tuple_pattern],
    [$._primary_expression, $.lambda_parameter],
    [$._primary_expression, $.case_pattern],
    [$._primary_expression, $.array_pattern],
    [$._primary_expression, $._pattern],
    [$._primary_expression, $.wildcard],
    [$._statement, $.block_lambda],
    [$._statement, $.assignment_statement],
    [$._statement, $.let_statement],
    [$._statement, $.expression_statement],
    [$._callee, $.named_type],
    [$._callee, $.named_type, $.range_bound],
    [$._callee, $._primary_expression, $.named_type],
    [$._expression, $._callee],
    [$._primary_expression, $._callee],
    [$.call_expression],
    [$.call_expression, $._expression],
    [$.call_expression, $.if_expression],
    [$.call_expression, $.match_expression],
    [$.call_expression, $.loop_expression],
    [$.call_expression, $.contract_clause],
    [$.call_expression, $.impl_definition],
    [$.call_expression, $.trait_definition],
    [$.call_expression, $.function_definition],
    [$.block, $.block_lambda],
    [$.match_body, $.block_lambda],
    [$.named_type, $.range_bound],
    [$.named_type, $._type],
    [$.binary_expression, $.statement_type],
    [$.named_type, $.statement_type],
    [$.range_type, $.statement_type],
    [$.tuple_type, $._type],
    [$.parameter, $.tuple_pattern],
    [$.parameter, $.bind_pattern],
    [$.lambda_parameter, $.tuple_pattern],
    [$.lambda_parameter, $.bind_pattern],
    [$.case_expression, $.case_pattern],
    [$.return_expression, $.call_expression],
    [$.return_expression, $.binary_expression],
    [$.return_expression, $.pipe_expression],
    [$.return_expression, $.fallback_expression],
    [$.return_expression, $.is_expression],
    [$.return_expression, $.range_expression],
    [$.return_expression, $.unary_expression],
    [$.return_expression, $.index_expression],
    [$.return_expression, $.field_expression],
    [$.result_type, $._type],
    [$.argument, $._expression],
    [$.with_statement, $._expression],
    [$.use_path, $.use_declaration],
    [$.struct_field, $.value_definition],
  ],

  rules: {
    source_file: $ => repeat($._item),

    _item: $ => choice(
      $.use_declaration,
      $.function_definition,
      $.struct_definition,
      $.type_alias_definition,
      $.enum_definition,
      $.trait_definition,
      $.effect_definition,
      $.effect_group_definition,
      $.impl_definition,
      $.derive_declaration,
      $.without_declaration,
      $.value_definition,
    ),

    visibility: _ => 'pub',

    // -------------------------------------------------------------------------
    // Top-level declarations
    // -------------------------------------------------------------------------

    use_declaration: $ => seq(
      'use',
      field('path', $.use_path),
      optional(seq('as', field('alias', $._ident))),
      optional($.use_list),
    ),

    use_path: $ => sep1($._ident, token.immediate('.')),

    use_list: $ => seq(
      '(',
      sepTrailing($.use_name, ','),
      ')',
    ),

    use_name: $ => seq(
      field('name', $._ident),
      optional(seq('as', field('alias', $._ident))),
    ),

    function_definition: $ => seq(
      optional($.visibility),
      $.function_signature,
      field('body', $.block),
    ),

    function_signature: $ => seq(
      'fn',
      field('name', $._ident),
      optional(field('type_parameters', $.generic_parameters)),
      field('parameters', $.parameters),
      optional(seq('->', field('return_type', $.result_type))),
      optional(field('effects', $.effect_list)),
      repeat($.contract_clause),
    ),

    result_type: $ => choice(
      seq(field('name', $._ident), ':', field('type', $._type)),
      $._type,
    ),

    generic_parameters: $ => seq(
      '[',
      sep1Trailing($.generic_parameter, ','),
      ']',
    ),

    generic_parameter: $ => seq(
      optional('out'),
      field('name', $._ident),
      optional(seq(':', field('bound', $._type))),
      optional(seq('=', field('default', choice($._type, $._expression)))),
    ),

    parameters: $ => seq(
      '(',
      optional(choice(
        seq(
          sep1($.parameter, ','),
          choice(
            optional(','),
            seq(';', sep1Trailing($.parameter, ',')),
          ),
        ),
        seq(';', sep1Trailing($.parameter, ',')),
      )),
      ')',
    ),

    parameter: $ => seq(
      field('pattern', choice($._ident, $.wildcard, $.tuple_pattern)),
      ':',
      optional(field('modifier', $.param_modifier)),
      field('type', $._type),
      optional(seq('=', field('default', $._expression))),
    ),

    param_modifier: _ => choice('take', 'mut'),

    effect_list: $ => seq(
      '<',
      sepTrailing($.effect_name, ','),
      '>',
    ),

    effect_name: $ => seq(
      optional(seq(field('module', $._ident), token.immediate('.'))),
      field('name', $._ident),
    ),

    contract_clause: $ => choice(
      seq(choice('requires', 'ensures'), $._expression),
      seq('decreases', sep1($._expression, ',')),
    ),

    value_definition: $ => seq(
      optional($.visibility),
      field('name', $._ident),
      optional(seq(':', field('type', $._type))),
      '=',
      field('value', $._expression),
    ),

    struct_definition: $ => seq(
      optional($.visibility),
      'struct',
      field('name', $._ident),
      optional(field('type_parameters', $.generic_parameters)),
      field('body', $.struct_body),
    ),

    struct_body: $ => seq(
      '{',
      repeat($.struct_field),
      '}',
    ),

    struct_field: $ => seq(
      optional($.visibility),
      field('name', $._ident),
      ':',
      field('type', $._type),
      optional(seq('=', field('default', $._expression))),
    ),

    type_alias_definition: $ => seq(
      optional($.visibility),
      'type',
      field('name', $._ident),
      optional(field('type_parameters', $.generic_parameters)),
      '=',
      field('type', $._type),
    ),

    enum_definition: $ => seq(
      optional($.visibility),
      'enum',
      field('name', $._ident),
      optional(field('type_parameters', $.generic_parameters)),
      field('body', $.enum_body),
    ),

    enum_body: $ => seq(
      '{',
      repeat($.enum_variant),
      '}',
    ),

    enum_variant: $ => seq(
      field('name', $.case_name),
      optional(seq(':', field('type', $._type))),
    ),

    case_name: $ => choice(
      $._ident,
      'fn',
      'match',
      'for',
      'loop',
    ),

    trait_definition: $ => seq(
      optional($.visibility),
      'trait',
      field('name', $._ident),
      optional(field('type_parameters', $.generic_parameters)),
      repeat(seq('requires', $._expression)),
      field('body', $.trait_body),
    ),

    trait_body: $ => seq(
      '{',
      repeat(seq(optional($.visibility), $.function_signature)),
      '}',
    ),

    effect_definition: $ => seq(
      optional($.visibility),
      'effect',
      field('name', $._ident),
      field('body', $.effect_body),
    ),

    effect_body: $ => seq(
      '{',
      repeat(seq(optional($.visibility), $.function_signature)),
      '}',
    ),

    effect_group_definition: $ => seq(
      optional($.visibility),
      'effects',
      field('name', $._ident),
      '=',
      field('effects', $.effect_list),
    ),

    impl_definition: $ => seq(
      'impl',
      optional(field('type_parameters', $.generic_parameters)),
      field('trait', $.named_type),
      repeat(seq('requires', $._expression)),
      field('body', $.impl_body),
    ),

    impl_body: $ => seq(
      '{',
      repeat($.function_definition),
      '}',
    ),

    derive_declaration: $ => seq(
      'derive',
      field('trait', $.effect_name),
      'for',
      field('target', $.effect_name),
    ),

    without_declaration: $ => seq(
      'without',
      field('trait', $.effect_name),
      'for',
      field('target', $.effect_name),
    ),

    // -------------------------------------------------------------------------
    // Statements and blocks
    // -------------------------------------------------------------------------

    block: $ => seq(
      '{',
      repeat($._statement),
      '}',
    ),

    _statement: $ => choice(
      $.mut_statement,
      $.let_statement,
      $.assignment_statement,
      $.with_statement,
      $.expression_statement,
    ),

    mut_statement: $ => seq(
      'mut',
      field('name', $._ident),
      optional(seq(':', field('type', $._type))),
      '=',
      field('value', $._expression),
    ),

    let_statement: $ => seq(
      field('pattern', choice($._ident, $.wildcard, $.tuple_pattern)),
      ':',
      field('type', $._type),
      '=',
      field('value', $._expression),
    ),

    assignment_statement: $ => seq(
      field('left', choice($.wildcard, $.tuple_pattern, $._expression)),
      field('operator', choice('=', '+=', '-=', '*=', '/=')),
      field('right', $._expression),
    ),

    with_statement: $ => seq(
      'with',
      optional(seq(field('pattern', $.bind_pattern), '=')),
      field('value', $._expression),
    ),

    expression_statement: $ => $._expression,

    // -------------------------------------------------------------------------
    // Patterns
    // -------------------------------------------------------------------------

    bind_pattern: $ => choice(
      $._ident,
      $.wildcard,
      seq('mut', $._ident),
      $.tuple_pattern,
    ),

    tuple_pattern: $ => seq(
      '(',
      sep1Trailing($.bind_pattern, ','),
      ')',
    ),

    _pattern: $ => choice(
      $.wildcard,
      $.mut_pattern,
      $.case_pattern,
      $.code_pattern,
      $.tuple_match_pattern,
      $.array_pattern,
      $.negative_literal,
      $.number_literal,
      $.char_literal,
      $.boolean_literal,
      $.string_literal,
      $.raw_string_literal,
      $._ident,
    ),

    mut_pattern: $ => seq('mut', $._ident),

    case_pattern: $ => prec.right(1, seq(
      choice(
        seq(
          optional(seq(field('module', $._ident), token.immediate('.'))),
          field('type', $._ident),
          token.immediate('.'),
        ),
        '.',
      ),
      field('variant', $.case_name),
      optional(seq('(', field('payload', $._pattern), ')')),
    )),

    code_pattern: $ => seq('code', $.block),

    tuple_match_pattern: $ => seq(
      '(',
      sepTrailing($._pattern, ','),
      ')',
    ),

    array_pattern: $ => seq(
      '[',
      sepTrailing($._pattern, ','),
      ']',
    ),

    // -------------------------------------------------------------------------
    // Expressions
    // -------------------------------------------------------------------------

    _expression: $ => choice(
      $.fallback_expression,
      $.pipe_expression,
      $.binary_expression,
      $.is_expression,
      $.range_expression,
      $.unary_expression,
      $.call_expression,
      $.index_expression,
      $.field_expression,
      $.return_expression,
      $.break_expression,
      $._primary_expression,
    ),

    fallback_expression: $ => prec.right(PREC.FALLBACK, seq(
      field('left', $._expression),
      '??',
      field('right', $._expression),
    )),

    pipe_expression: $ => prec.left(PREC.PIPE, seq(
      field('left', $._expression),
      '|>',
      field('right', $._expression),
    )),

    binary_expression: $ => {
      /** @type {[number, string, 'left' | 'right'][]} */
      const table = [
        [PREC.OR, 'or', 'left'],
        [PREC.AND, 'and', 'left'],
        [PREC.COMPARE, '==', 'left'],
        [PREC.COMPARE, '!=', 'left'],
        [PREC.COMPARE, '<', 'left'],
        [PREC.COMPARE, '<=', 'left'],
        [PREC.COMPARE, '>', 'left'],
        [PREC.COMPARE, '>=', 'left'],
        [PREC.ADD, '+', 'left'],
        [PREC.ADD, '-', 'left'],
        [PREC.MUL, '*', 'left'],
        [PREC.MUL, '/', 'left'],
        [PREC.MUL, '%', 'left'],
        [PREC.MUL, '@', 'left'],
        [PREC.POWER, '^', 'right'],
      ];
      return choice(...table.map(([precedence, op, assoc]) =>
        (assoc === 'right' ? prec.right : prec.left)(precedence, seq(
          field('left', $._expression),
          field('operator', op),
          field('right', $._expression),
        )),
      ));
    },

    is_expression: $ => prec.left(PREC.COMPARE, seq(
      field('value', $._expression),
      'is',
      field('pattern', $._pattern),
    )),

    range_expression: $ => prec.left(PREC.RANGE, seq(
      field('start', $._expression),
      '..',
      field('end', $._expression),
    )),

    unary_expression: $ => choice(
      prec(PREC.NOT, seq('not', field('operand', $._expression))),
      prec(PREC.UNARY, seq(choice('-', 'try'), field('operand', $._expression))),
    ),

    _callee: $ => choice(
      $._ident,
      $.field_expression,
      $.index_expression,
      $.call_expression,
      $.parenthesized_expression,
    ),

    call_expression: $ => choice(
      prec.dynamic(2, prec.left(PREC.POSTFIX, seq(
        field('function', $._callee),
        field('arguments', $.arguments),
      ))),
      prec.dynamic(1, seq(
        field('function', $._callee),
        field('arguments', $.arguments),
        field('trailing_lambda', $._lambda),
      )),
      prec.dynamic(1, seq(
        field('function', $._callee),
        field('trailing_lambda', $._lambda),
      )),
    ),

    arguments: $ => seq(
      '(',
      optional(choice(
        seq(
          $.struct_update,
          optional(seq(',', sepTrailing($.argument, ','))),
        ),
        sep1Trailing($.argument, ','),
      )),
      ')',
    ),

    struct_update: $ => seq(
      '..',
      optional('take'),
      field('base', $._expression),
    ),

    argument: $ => seq(
      optional(seq(field('name', $._ident), ':')),
      optional(field('modifier', $.param_modifier)),
      field('value', $._expression),
    ),

    index_expression: $ => prec.left(PREC.POSTFIX, seq(
      field('object', $._expression),
      '[',
      sep1Trailing($.index_argument, ','),
      ']',
    )),

    index_argument: $ => choice(
      $.range_index,
      $._expression,
    ),

    range_index: $ => seq(
      optional(field('start', $._expression)),
      '..',
      optional(field('end', $._expression)),
    ),

    field_expression: $ => prec.left(PREC.POSTFIX, seq(
      field('object', $._expression),
      token.immediate('.'),
      field('field', $.case_name),
    )),

    return_expression: $ => prec.right(0, seq(
      'return',
      optional(field('value', $._expression)),
    )),

    break_expression: _ => 'break',

    _primary_expression: $ => choice(
      $._ident,
      $.number_literal,
      $.char_literal,
      $.boolean_literal,
      $.string_literal,
      $.raw_string_literal,
      $.parenthesized_expression,
      $.tuple_expression,
      $.unit_literal,
      $.array_literal,
      $.case_expression,
      $.if_expression,
      $.match_expression,
      $.for_expression,
      $.loop_expression,
      $.code_expression,
      $._lambda,
    ),

    parenthesized_expression: $ => seq('(', $._expression, ')'),

    tuple_expression: $ => seq(
      '(',
      $._expression,
      ',',
      sep1Trailing($._expression, ','),
      ')',
    ),

    unit_literal: _ => seq('(', ')'),

    array_literal: $ => seq(
      '[',
      sepTrailing($._expression, ','),
      ']',
    ),

    case_expression: $ => prec.right(seq(
      '.',
      field('variant', $.case_name),
      optional(field('arguments', $.arguments)),
    )),

    if_expression: $ => seq(
      'if',
      field('condition', $._expression),
      field('consequence', $.block),
      optional(seq(
        'else',
        field('alternative', choice($.block, $.if_expression)),
      )),
    ),

    match_expression: $ => seq(
      'match',
      field('value', $._expression),
      field('body', $.match_body),
    ),

    match_body: $ => seq(
      '{',
      repeat($.match_arm),
      '}',
    ),

    match_arm: $ => seq(
      field('pattern', $._pattern),
      field('body', $.block),
    ),

    for_expression: $ => seq(
      'for',
      sep1(choice($._ident, $.wildcard), ','),
      field('body', $.block),
    ),

    loop_expression: $ => seq(
      'loop',
      optional(choice(
        seq(
          field('binding', choice($._ident, $.wildcard, $.tuple_pattern)),
          'in',
          optional('take'),
          field('iterator', $._expression),
          repeat($.invariant_clause),
        ),
        seq(
          'decreases',
          sep1($._expression, ','),
        ),
      )),
      field('body', $.block),
    ),

    invariant_clause: $ => seq('invariant', $._expression),

    code_expression: $ => prec(1, seq('code', $.block)),

    _lambda: $ => choice(
      $.fn_lambda,
      $.block_lambda,
    ),

    fn_lambda: $ => seq(
      'fn',
      optional(field('type_parameters', $.generic_parameters)),
      '(',
      sepTrailing($.lambda_parameter, ','),
      ')',
      optional(seq('->', field('return_type', $._type))),
      field('body', $.block),
    ),

    block_lambda: $ => seq(
      '{',
      optional(seq(
        sep1($.lambda_parameter, ','),
        '->',
      )),
      repeat($._statement),
      '}',
    ),

    lambda_parameter: $ => seq(
      field('pattern', choice($._ident, $.wildcard, $.tuple_pattern)),
      optional(seq(
        ':',
        optional(field('modifier', $.param_modifier)),
        field('type', $._type),
      )),
    ),

    // -------------------------------------------------------------------------
    // Types
    // -------------------------------------------------------------------------

    _type: $ => choice(
      $.named_type,
      $.range_type,
      $.array_type,
      $.tuple_type,
      $.unit_type,
      $.function_type,
      $.statement_type,
    ),

    named_type: $ => seq(
      optional(seq(field('module', $._ident), token.immediate('.'))),
      field('name', $._ident),
      optional(field('type_arguments', $.type_arguments)),
    ),

    type_arguments: $ => seq(
      '[',
      sep1Trailing($._type_argument, ','),
      ']',
    ),

    _type_argument: $ => choice(
      $._type,
      $._expression,
    ),

    range_type: $ => seq(
      field('start', $.range_bound),
      '..',
      field('end', $.range_bound),
    ),

    range_bound: $ => choice(
      $.negative_literal,
      $.number_literal,
      $.char_literal,
      seq($._ident, optional(seq(token.immediate('.'), 'size'))),
    ),

    array_type: $ => seq(
      '[',
      sep1Trailing($._expression, ','),
      ']',
      field('element', $._type),
    ),

    tuple_type: $ => seq(
      '(',
      sep1Trailing($._type, ','),
      ')',
    ),

    unit_type: _ => prec.dynamic(1, seq('(', ')')),

    function_type: $ => prec.right(PREC.TYPE_FN, seq(
      'fn',
      '(',
      sepTrailing($.function_type_parameter, ','),
      ')',
      optional(seq('->', field('return_type', $._type))),
      optional(field('effects', $.effect_list)),
    )),

    function_type_parameter: $ => seq(
      optional(seq(choice($._ident, $.wildcard), ':')),
      optional(field('modifier', $.param_modifier)),
      field('type', $._type),
    ),

    statement_type: $ => choice(
      prec.left(PREC.COMPARE, seq(
        field('left', $._expression),
        field('operator', choice('==', '!=', '<', '<=', '>', '>=')),
        field('right', $._expression),
      )),
      prec.left(PREC.OR, seq($.statement_type, 'or', $.statement_type)),
      prec.left(PREC.AND, seq($.statement_type, 'and', $.statement_type)),
      prec(PREC.NOT, seq('not', $.statement_type)),
    ),

    // -------------------------------------------------------------------------
    // Literals & Tokens
    // -------------------------------------------------------------------------

    negative_literal: $ => seq('-', $.number_literal),

    number_literal: _ => token(choice(
      /0x[0-9a-fA-F][0-9a-fA-F_]*/,
      /0b[01][01_]*/,
      /[0-9][0-9_]*\.[0-9][0-9_]*([eE][+-]?[0-9][0-9_]*)?/,
      /[0-9][0-9_]*[eE][+-]?[0-9][0-9_]*/,
      /[0-9][0-9_]*/,
    )),

    char_literal: _ => token(seq(
      "'",
      choice(
        /[^'\\\n]/,
        /\\['\\nrt]/,
      ),
      "'",
    )),

    boolean_literal: _ => choice('true', 'false'),

    string_literal: $ => seq(
      '"',
      repeat(choice(
        $.string_content,
        $.escape_sequence,
        $.string_interpolation,
      )),
      '"',
    ),

    string_content: _ => token.immediate(prec(1, /[^"\\{}\n]+/)),

    escape_sequence: _ => token.immediate(/\\["\\{}nrt]/),

    string_interpolation: $ => seq(
      '{',
      $._expression,
      '}',
    ),

    raw_string_literal: _ => token(choice(
      /#"([^"\n]|"+[^"#\n])*"+#/,
      /##"([^"\n]|"(#?")*#?[^"#\n])*"(#?")*##/,
      /###"([^"\n]|"(#{0,2}")*#{0,2}[^"#\n])*"(#{0,2}")*###/,
    )),

    wildcard: _ => '_',

    _ident: $ => choice(
      $.identifier,
      alias('type', $.identifier),
      alias('code', $.identifier),
      alias('decreases', $.identifier),
      alias('invariant', $.identifier),
    ),

    identifier: _ => /[a-zA-Z][a-zA-Z0-9_]*|_[a-zA-Z0-9_]+/,

    comment: _ => token(seq('//', /[^\n]*/)),
  },
});
