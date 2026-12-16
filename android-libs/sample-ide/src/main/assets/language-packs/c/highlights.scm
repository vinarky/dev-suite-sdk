(comment) @comment
(string_literal) @string
(char_literal) @string
(number_literal) @number
(null) @constant.builtin
(primitive_type) @type
(type_identifier) @type
(function_declarator declarator: (identifier) @function)
(call_expression function: (identifier) @function)
["if" "else" "for" "while" "do" "switch" "case" "default" "return" "break" "continue" "struct" "typedef" "enum" "union" "const" "static" "extern" "sizeof" "#include" "#define"] @keyword
