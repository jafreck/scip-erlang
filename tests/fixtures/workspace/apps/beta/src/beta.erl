-module(beta).
-moduledoc "Beta helper module.".
-export([twice/1, wrap/1]).
-export_type([tagged/1, secret/0]).

-type tagged(T) :: {tag, T}.
-opaque secret() :: binary().

-doc "Doubles an integer.".
-spec twice(integer()) -> integer().
twice(Value) ->
    Value * 2.

-spec wrap(T) -> tagged(T).
wrap(Item) ->
    {tag, Item}.
