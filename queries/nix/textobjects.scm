; From nvim-treesitter/nvim-treesitter-textobjects at 5c7b026 (Apache-2.0). Several captures with one
; name in a match form one object; #offset! is not applied (it only shapes objects Prowl does not bind).
; named function
(binding
  (function_expression)) @function.outer

; anonymous function
(function_expression
  (_) ; argument
  (_) @function.inner) @function.outer

(function_expression
  (formals
    (formal) @parameter.inner))

(function_expression
  (_) @parameter.outer
  (_))

(comment) @comment.outer

(if_expression
  (_) @conditional.inner) @conditional.outer

[
  (integer_expression)
  (float_expression)
] @number.inner
