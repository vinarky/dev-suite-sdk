(comment) @comment
(string) @string
(integer) @number
(float) @number
[(true) (false) (none)] @constant.builtin
(function_definition name: (identifier) @function)
(class_definition name: (identifier) @type)
(call function: (identifier) @function)
(decorator) @attribute
["def" "class" "if" "elif" "else" "for" "while" "in" "return" "import" "from" "as" "with" "try" "except" "finally" "raise" "pass" "break" "continue" "lambda" "yield" "async" "await" "and" "or" "not" "is"] @keyword
