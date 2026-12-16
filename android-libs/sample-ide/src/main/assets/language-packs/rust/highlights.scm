(line_comment) @comment
(block_comment) @comment
(string_literal) @string
(raw_string_literal) @string
(char_literal) @string
(integer_literal) @number
(float_literal) @number
(boolean_literal) @constant.builtin
(type_identifier) @type
(primitive_type) @type.builtin
(function_item name: (identifier) @function)
(call_expression function: (identifier) @function)
(macro_invocation macro: (identifier) @function.macro)
(mutable_specifier) @keyword
(crate) @keyword
["fn" "let" "const" "static" "pub" "struct" "enum" "impl" "trait" "for" "in" "while" "loop" "if" "else" "match" "return" "use" "mod" "where" "async" "await" "unsafe" "type" "as"] @keyword
