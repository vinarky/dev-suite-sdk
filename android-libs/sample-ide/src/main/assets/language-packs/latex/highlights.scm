(line_comment) @comment
(block_comment) @comment

(generic_command
  command: (command_name) @function)

(begin
  command: _ @keyword
  name: (curly_group_text
    text: (text) @type))

(end
  command: _ @keyword
  name: (curly_group_text
    text: (text) @type))

(section
  command: _ @keyword
  text: (curly_group) @string)

(subsection
  command: _ @keyword
  text: (curly_group) @string)

(subsubsection
  command: _ @keyword
  text: (curly_group) @string)

(title_declaration
  command: _ @keyword)

(author_declaration
  command: _ @keyword)

(class_include
  command: _ @keyword)

(package_include
  command: _ @keyword)

(citation
  command: _ @function.macro)

(label_definition
  command: _ @function.macro)

(label_reference
  command: _ @function.macro)

(inline_formula) @string
(displayed_equation) @string
(math_environment) @string
