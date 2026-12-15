(line_comment) @comment
(block_comment) @comment
(string_literal) @string
(character_literal) @string
(decimal_integer_literal) @number
(decimal_floating_point_literal) @number
[(true) (false) (null_literal)] @constant.builtin
(type_identifier) @type
(method_declaration name: (identifier) @function)
(method_invocation name: (identifier) @function)
["class" "interface" "enum" "extends" "implements" "public" "private" "protected" "static" "final" "void" "int" "long" "double" "float" "boolean" "if" "else" "for" "while" "return" "new" "import" "package" "try" "catch" "throw"] @keyword
