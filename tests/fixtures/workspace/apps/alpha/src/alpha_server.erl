-module(alpha_server).
-behaviour(gen_server).
-export([init/1, handle_call/3, handle_cast/2]).

init(State) ->
    {ok, State}.

handle_call(_Request, _From, State) ->
    {reply, ok, State}.

handle_cast(_Message, State) ->
    {noreply, State}.
