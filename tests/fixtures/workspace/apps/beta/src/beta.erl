-module(beta).
-export([twice/1]).

-spec twice(integer()) -> integer().
twice(Value) ->
    Value * 2.
