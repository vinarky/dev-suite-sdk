(comment) @comment
(string) @string
(template_string) @string
(number) @number
[(true) (false) (null) (undefined)] @constant.builtin
(function_declaration name: (identifier) @function)
(call_expression function: (identifier) @function)
(property_identifier) @property
["function" "const" "let" "var" "if" "else" "for" "while" "return" "import" "export" "from" "default" "class" "extends" "new" "async" "await" "try" "catch" "throw"] @keyword
