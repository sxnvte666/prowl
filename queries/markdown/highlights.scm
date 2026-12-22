; Markdown blocks (tree-sitter-grammars/tree-sitter-markdown); after nvim-treesitter's (Apache-2.0), with
; `markup.*` names. The text inside blocks is the markdown_inline layer's.
(atx_heading (inline) @markup.heading)
(setext_heading (paragraph) @markup.heading)

[
  (atx_h1_marker)
  (atx_h2_marker)
  (atx_h3_marker)
  (atx_h4_marker)
  (atx_h5_marker)
  (atx_h6_marker)
  (setext_h1_underline)
  (setext_h2_underline)
] @markup.heading.marker

[
  (indented_code_block)
  (fenced_code_block)
] @markup.raw.block

(fenced_code_block_delimiter) @punctuation.delimiter
(info_string) @label

(link_destination) @markup.link.url
(link_label) @markup.link.label
(link_title) @string

[
  (list_marker_plus)
  (list_marker_minus)
  (list_marker_star)
  (list_marker_dot)
  (list_marker_parenthesis)
] @markup.list

[
  (task_list_marker_checked)
  (task_list_marker_unchecked)
] @markup.list.checked

[
  (block_continuation)
  (block_quote_marker)
] @markup.quote

[
  (thematic_break)
  (pipe_table_delimiter_row)
  "|"
] @punctuation.special

(pipe_table_header (pipe_table_cell) @markup.heading)

(backslash_escape) @escape
