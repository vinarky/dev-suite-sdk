(comment) @comment
(string) @string
(number) @number
[(true) (false)] @constant.builtin
(function_definition name: (identifier) @function)
(function_call name: (identifier) @function)
["function" "end" "if" "elseif" "else" "for" "while" "switch" "case" "otherwise" "try" "catch" "return" "break" "continue" "global" "persistent"] @keyword
