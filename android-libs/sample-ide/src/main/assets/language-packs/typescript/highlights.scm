(comment) @comment
(string) @string
(template_string) @string
(number) @number
[(true) (false) (null) (undefined)] @constant.builtin
(type_identifier) @type
(predefined_type) @type.builtin
(function_declaration name: (identifier) @function)
(call_expression function: (identifier) @function)
["interface" "type" "enum" "implements" "function" "const" "let" "var" "if" "else" "for" "while" "return" "import" "export" "from" "class" "async" "await"] @keyword
