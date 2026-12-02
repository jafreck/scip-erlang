-module(alpha).
-moduledoc "Semantic indexing fixture.".
-behaviour(alpha_behaviour).
-include("shared.hrl").
-include_lib("beta/include/beta.hrl").
-import(beta, [wrap/1]).
-deprecated([{legacy, 1, "use run/1"}]).
-export([
    run/1,
    run/2,
    handle/1,
    shadow/1,
    clauses/1,
    unicode/1,
    records/1,
    funs/1,
    legacy/1,
    literals/0
]).
-export_type([state/0]).

-record(local, {value = 0 :: integer()}).
-record(same, {same = 0 :: integer()}).
-type state() :: #local{} | #shared{} | beta:tagged(integer()).

-doc "Entry point delegating across modules and dependencies.".
-spec run(integer()) -> state().
run(Value) ->
    #local{value = example_dep:decorate(beta:twice(?ADD(Value)))}.

run(Left, Right) ->
    #shared{value = beta:twice(Left + Right + ?VALUE + ?VALUE())}.

handle(Value) ->
    lists:reverse([Value]).

shadow(Value) ->
    Function = fun(Value) -> Value + 1 end,
    {Value, Function(Value)}.

clauses(0) -> 0;
clauses(Number) -> clauses(Number - 1).

unicode(Value) ->
    Text = <<"café"/utf8>>, {Text, 'strange-module':'with space'(Value)}.

records(Input) ->
    Rec = #local{value = Input},
    Updated = Rec#local{value = Rec#local.value + #local.value},
    #local{value = Out} = Updated,
    Box = #beta_box{item = ?BETA_TAG},
    {Out, Box, (same())#same.same}.

funs(Input) ->
    Remote = fun beta:twice/1,
    Local = fun legacy/1,
    Loop = fun Step(0) -> 0; Step(N) -> Step(N - 1) end,
    {Remote(Input), Local(Input), wrap(Loop(Input))}.

legacy(Value) ->
    run(Value).

literals() ->
    Doc =
        """
        triple quoted "text" with same
        """,
    {Doc, 16#ff, 2#1010, $\x{61}, $\^a, $\', same()}.

same() ->
    #same{same = 1}.
