(comment) @comment
(string_literal) @string
(number_literal) @number
[(true) (false) (nullptr)] @constant.builtin
(primitive_type) @type
(type_identifier) @type
(function_declarator declarator: (identifier) @function)
(call_expression function: (identifier) @function)
["class" "struct" "namespace" "template" "typename" "using" "public" "private" "protected" "virtual" "override" "const" "constexpr" "auto" "if" "else" "for" "while" "return" "new" "delete"] @keyword
