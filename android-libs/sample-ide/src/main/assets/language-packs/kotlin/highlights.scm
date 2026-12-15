(line_comment) @comment
(multiline_comment) @comment
(string_literal) @string
(integer_literal) @number
(real_literal) @number
(boolean_literal) @constant.builtin
(null_literal) @constant.builtin
(type_identifier) @type
(function_declaration (simple_identifier) @function)
["fun" "val" "var" "class" "object" "interface" "enum" "data" "sealed" "if" "else" "when" "for" "while" "return" "package" "import" "private" "public" "internal" "override" "suspend" "null"] @keyword
