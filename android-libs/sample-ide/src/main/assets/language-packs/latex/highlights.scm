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

(part
  command: _ @keyword
  text: (curly_group
    (_) @string))

(chapter
  command: _ @keyword
  text: (curly_group
    (_) @string))

(section
  command: _ @keyword
  text: (curly_group
    (_) @string))

(subsection
  command: _ @keyword
  text: (curly_group
    (_) @string))

(subsubsection
  command: _ @keyword
  text: (curly_group
    (_) @string))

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

[
  "$"
  "$$"
  "\\("
  "\\)"
  "\\["
  "\\]"
] @operator
