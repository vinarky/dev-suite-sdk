(comment) @comment
(interpreted_string_literal) @string
(raw_string_literal) @string
(int_literal) @number
(float_literal) @number
[(true) (false) (nil)] @constant.builtin
(type_identifier) @type
(function_declaration name: (identifier) @function)
(call_expression function: (identifier) @function)
["func" "var" "const" "type" "struct" "interface" "package" "import" "if" "else" "for" "range" "switch" "case" "return" "go" "defer" "select" "chan" "map"] @keyword
