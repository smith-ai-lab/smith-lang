---
type: specification
title: HTTP server
description: std.http, with which a program answers HTTP requests with plain functions, each given its parameters from the path, the query, and the body, Respond, by which what a function gives becomes the response, and at, which puts a server of messages at a path.
status: partial
built:
  - "`std.http`, with `Request`, `Response`, `Status` and the errors `NotFound`, `BadRequest`, and `Unauthorized` with 404, 400, and 401, and the readers of a request's parts: `segments`, `route_match`, which gives each `:name` part of a path that a pattern fits, and `query_parts`"
  - "`Params`, which a type that is told of the parameters of a function says them in order with each marked as read from the body or not, and `Reading` with `FromRequest`, which reads a struct of those parameters from the parts of the path, the members of the query, and the body, as `Deserialize` reads it: a part as the type of its parameter by [`from_text`](text.md#reading-a-value-from-a-text), and a struct, an enum, a list, or a tuple from the body as JSON"
  - "`Respond`, whose function `respond(value)` gives a `Response`: `Serialize` gives it for every type with `Serialize`, as JSON with status 200 and the header `content-type: application/json`, and the library writes `impl`s for `Html` (status 200, `text/html; charset=utf-8`), `Text` (200, `text/plain; charset=utf-8`), `Redirect` (302 with the header `location`), `()` (204, no body), and `Result[T, E]` for a `T` with `Respond` and an `E` with `Status` and `Serialize`, which is the response of the value, or status `status(e)` with `e` as JSON; a type's own `impl` is the one used, as [Traits](../language/traits.md#when-two-impls-fit) says"
  - "the effect `Http`, whose operations `request` and `send` are what a deployment answers, `routes`, the handler that asks `http` for the request, answers it with the first route whose method and path it fits and with 404 when none does, and gives the response to `http`, and `get`, `post`, `put`, `patch`, and `delete`, which each take a path and a function, read its parameters from the request by `FromRequest`, call it through `Function`, answer with what it gives by `Respond`, and answer 400 with the path and the problem of the `ReadError` as JSON when the request does not fit; the effects of the function are asked of the handlers in force where its name is written, so a `with` of a handler of them is written before `with routes()`"
  - "`FromRequest`, which `get` and the other methods require of the struct of the function's parameters, is found for it only when each parameter has `FromText` (or is an `Option` of a type that has it) except at most one that has `Deserialize`, read from the body; a function with a parameter that is neither, or with two for the body, is refused where its name is given, with an error that names the parameters, and a type of a program's own `FromText` is refused as not used by a route yet"
  - "`listen(port: p)` of `std.http` on Linux, macOS, and Windows, on x86-64 and arm64, which answers `http` from a socket as [Where the requests come from](#where-the-requests-come-from) says, with each connection in a task of its own, on Linux and on macOS, so that a connection that says nothing holds up no other and 1,000 connections held open at once are each answered, and one connection at a time on Windows, where every call waits where it is, with `with arena()` around each request so that a connection serving requests asks the system for the same memory after 50 requests as after 2,000, and with the frame and the stack of a connection given back when it ends, so that a second wave of 1,000 connections asks the system for no more than the first, and a head of at most 16384 bytes and a body of at most a megabyte, read by `std.http1` whether it has a length or comes in chunks"
  - "`listen` returns when `accept` gives `.closed`, after the connections it took have been served, which a test handler of `Net` that keeps what `write` was given does, and what `write` was given is read after `listen` has returned, for every order that a scheduler of a test of any seed runs the connections in"
  - "`Response` is an enum of `headers_only`, a `HeadersOnly` of a status and headers, and `with_body`, a `WithBody` that also has a `body` that is a `Payload` of [`std.message`](message.md), which `json`, `form`, `text`, `html`, and `bytes` make, and a proof field `has_body` that the status is 200 or more and is not 204 or 304, so a `WithBody` of any other status is refused where it is written, with the goal stated, and `status` gives the status of either; a status is a `100..600`, as `Status.status` gives; `listen` writes the `content-type` and the `content-length` of the payload of a `with_body`, and `content-length: 0` and no `content-type` for a `headers_only`; a header of a response is a `HeaderName` and a `HeaderValue` of `std.message`, which only `header_name` and `header_value` make from texts written out, where the program is built, and `check_name` and `check_value` make from texts known when it runs, as a `Result` with a `HeaderError`; a `header_name` of a text that is no token, or is `content-type`, `content-length`, `connection`, or `transfer-encoding` in any case of its letters, and a `header_value` of a text with a line break, are refused where they are written, with the call and its text in the message; `Request.method` is the `Method` of `std.message`, and a request whose method is not one of its cases is answered 501 and the connection is closed"
  - "`at(path, body)` of `std.http`, which answers `Messages` from each POST request to `path` with the request body and headers (names in small letters) as `Incoming`, translates `Reply` (`.answer` as 200 `application/json`, `.nothing` as 202 with no body, `.refused` as its 4xx status with `application/json`), and answers any other method to `path` with 405; tools inside `at` share effects with sibling routes"
  - "`Caller`, the effect `Identity` with `caller()`, and `bearer(check)` of `std.http`, which guards the routes that follow under `with routes()` by checking the `Authorization` header (case-insensitive name) for `Bearer <token>` with a non-empty token that `check` accepts with `.some(c)`, answering 401 without running the route otherwise and answering `Identity` with `c` when accepted; routes before `with bearer(check)` do not require `Identity`, routes carrying `Identity` before a guard are refused at compile time, and `Routing`'s operations are `pub` so programs write their own guards over `Routing` and `Identity`"
  - "compile-time checking of route paths in `get`, `post`, `put`, `patch`, and `delete`: each requires a plain string literal path and checks that every `:name` part of the path matches a parameter of the function, refusing any missing parameter with one error at the path naming both the parameter and the function"
  - "`body_text(resp)` and `dispatch(method, path; query, headers, body) { ... }` of `std.http`, for reading a `Response` body as `str` (or `\"\"` when it has none or is not UTF-8) and dispatching a single in-memory HTTP request to an `Http`-handled block without sockets"
  - "`Sse` (`sse_send`, `sse_comment`), `SseEvent`, `SseStatus`, `SseFrame`, `CapturedSse`, `format_sse_event`, `format_sse_comment`, `sse(path, handler)`, and `capture_sse(body; close_after)` of `std.http`, with CR/LF rejection in `event` and `id`, safe multi-line `data:` and comment splitting, `Last-Event-ID` header forwarding and 405 on non-GET under `with routes()`, synchronous chunked `text/event-stream` streaming in `listen` (with per-event `with arena()` safety and `.closed` on peer disconnect), and deterministic in-memory SSE capture with simulated disconnect"
  - "not the reading of a percent sign in a part"
---

# HTTP server

`std.http` makes a program a server of HTTP. A route is a method, a path, and a plain function that answers it. The function's parameters are read from the request, and what it gives is the response.

```
use std.http (routes, get, post, Status, NotFound)

struct User {
  id: u64
  name: str
}

struct NewUser {
  name: str
}

fn user(id: u64) -> Result[User, NotFound] <store>

fn create_user(new: NewUser) -> User <store>

fn main() <Http, store, Alloc> {
  with routes()
  get("/users/:id", user)
  post("/users", create_user)
}
```

`GET /users/7` calls `user(7)` and answers with the user as JSON. `POST /users` with the body `{"name":"Ana"}` calls `create_user` with a `NewUser` read from it. `routes` is written with [`with`](../language/with.md), so the lines after it are the routes, and they are run for each request.

## Where a parameter comes from

- A parameter whose name stands after a `:` in the path is read from that part of the path. `get("/users/:id", user)` reads `id` from the second part, as the type of the parameter, so `/users/x` does not fit a `u64`.
- A parameter that is a struct, an enum, a list, or a tuple is read from the body, as JSON. A function has at most one.
- Every other parameter is read from the query, by its name, and an `Option` or a parameter with a default may be left out, so `fn search(text: str, limit: u64 = 20)` answers `/search?text=a`.

A path that names a part the function has no parameter for is refused when the program is built, and so is a function with two parameters for the body. The compiler does not build `std.http`, so no words are quoted.

A request whose parts do not fit the parameters never reaches the function. The library answers 400, with the path and the problem of the [`ReadError`](deserialize.md) as JSON. A request that fits no route is answered 404.

## What a function gives

What a function gives says what the response is, through the trait `Respond`.

```
trait Respond[T] {
  fn respond(value: T) -> Response <Alloc>
}
```

| A function gives | The response is |
| --- | --- |
| A struct, an enum, a list, a number, or any type with [`Serialize`](serialize.md) | Status 200, with the value as JSON, a `json` payload |
| An [`Html`](html.md) | Status 200, with the page, an `html` payload |
| `Text(text: "...")` | Status 200, with the text as it is, a `text` payload |
| `Redirect(to: "/login")` | Status 302, with the header `location` set to that place and no body, and status 500 with no header and no body when the place holds a line break |
| `()` | Status 204, with no body |

`Respond` is given to every type that has `Serialize`, as JSON, in the way `Serialize` is given to a type whose parts have it. A type's own `impl` takes the place of the one it is given, which is how `Html`, `Text`, `Redirect`, and `()` answer as they do, and how a type of a program's own answers as it likes: a type that holds a picture writes an `impl` that gives its bytes and says what they are. Nothing of the library's types is special.

```
fn user(id: Nat) -> Result[User, NotFound] <store>

fn notes_page(user: User) -> Html <store>

fn logout() -> Redirect <store>
```

A function that can fail gives a `Result[T, E]`, and the type of the error says its status, through the trait `Status`.

```
trait Status[E] {
  fn status(e: E) -> 100..600
}

struct Taken {
  name: str
}

impl Status[Taken] {
  fn status(e: Taken) -> 100..600 { 409 }
}
```

`.ok(v)` is the response of `v`, by `Respond`. `.err(e)` is a response of status `status(e)` whose body is `e` as JSON, or no body when that status has none. An error that is an enum says the status of each case with a `match`. A route whose function gives an error with no `Status` is refused when the program is built, so no failure is answered with a status nobody chose. The library has `NotFound`, `BadRequest`, and `Unauthorized`, with 404, 400, and 401.

`Text` and `Redirect` are structs of `std.http`, so a file that imports `Text` from `std.http` and `Text` from [`std.text`](text.md) writes one of them with its module.

A response that a function writes itself, as `impl Respond[Picture]` does, is a `with_body` whose body is made by the functions of [`std.message`](message.md), which say its type and its length, so it never names them.

```
use std.http (Respond, Response, WithBody)
use std.message (bytes, header_value)

struct Picture {
  png: List[Byte]
}

impl Respond[Picture] {
  fn respond(value: Picture) -> Response <Alloc> {
    Response.with_body(WithBody(status: 200, headers: [], body: bytes(value.png, header_value("image/png"))))
  }
}
```

A function of a route is a plain function. It names nothing of HTTP unless it gives one of the library's errors, so it is called from other code and tested as any function is, and the same function may be a tool of an [MCP](mcp.md) server.

## A server of messages at a path

`at` puts what follows it at a path. The block it is given asks for messages through the effect `Messages`, as an [MCP](mcp.md) server does, and `at` answers that effect from the requests to its path: [`message`](mcp.md#where-the-messages-come-from) is the body of the request with its headers, and what `answer` is given is the response, with the status it says. `at` reads nothing of the message and checks nothing of the protocol. A request to the path that is not a POST is answered 405.

```
fn main() <Http, store, Alloc> {
  with routes()
  get("/health", health)
  at("/mcp") {
    with server(name: "notes", version: "1")
    tool(add_note)
    tool(list_notes)
  }
}
```

`server` is the function it is when it stands alone. It does not know of `at`, and `at` does not know of MCP: anything that asks for messages is put at a path the same way.

## Who may call

A guard decides, before a route runs, whether the request may reach it. It is written with [`with`](../language/with.md), and the routes after it in its block are the ones it guards.

```
use std.http (Caller, Identity, bearer, caller, get, routes)

fn check(token: str) -> Option[Caller] <Store>

fn health() -> str { "ok" }

fn my_notes() -> List[Note] <Identity, Store> {
  notes_of(caller().subject)
}

fn main() <Http, Store, Alloc> {
  with routes()
  get("/health", health)
  with bearer(check)
  get("/notes", my_notes)
}
```

`/health` is answered for anyone. A request to `/notes` reaches `my_notes` only when it carries `Authorization: Bearer` with a token for which `check` gives `.some`. Any other request to it is answered 401, and `my_notes` does not run.

```
effect Identity {
  fn caller() -> Caller
}

struct Caller {
  subject: str
  scopes: List[str]
}

fn bearer[T](check: fn(token: str) -> Option[Caller], body: fn() -> T <Identity>) -> T
```

- **Who is calling is an effect.** `bearer` answers `Identity` for the routes it guards, with the `Caller` that `check` gave. A function that needs to know who is calling carries `Identity` and calls `caller()`.
- **A route that is not guarded cannot ask.** `get("/notes", my_notes)` written before the `with bearer(check)` line is refused when the program is built, because `my_notes` carries `Identity` and nothing there answers it. So a route that needs a caller cannot be left open by mistake.
- **A guard is a function,** and a program writes its own in the same way: one that answers `Identity` from a cookie, or one that asks for a scope and answers 403 without it.

## Where the requests come from

`routes` asks for each request and gives each response through the effect `Http`, and does not know where they come from. What answers `Http` is the deployment and not the program. A native executable, for every system Smith builds for, listens on a socket. In a [WebAssembly module](../compiler/backends.md#the-host-of-a-webassembly-module) the operations of `Http` are imports, which a host that is called for each request supplies. A test answers `Http` with a handler of its own that gives the requests it wants, so a server is tested with no network. The source is the same for all of them, and what a deployment needs told, as the port a socket listens on, is said in `project.smith` and not in the program, as [Deployments](../language/deployments.md) says.

```
fn listen[T](body: fn() -> T <Http>; port: 1..65536) -> T <Net, Alloc, Diverge>
  requires Discard[T]
```

`listen` is the handler of a native executable. It answers `Http` for the block it is given by listening on the port, through `Net`, and is installed with `with listen(port: 8080)`. The port is a `1..65536`, so `listen(port: 70000)` is refused where it is written, and a port that is known only when the program runs is made one by `narrow` of [`std.int`](int.md), or is a flag of a deployment whose type is `1..65536`. A server serves until its listener is closed. A real server's `accept` says so only when [`smith --watch`](../language/project-tasks.md#watching-a-task) stops the run, so `listen` carries `Diverge`, and so does the deployment that installs it, and `listen` gives the `T` that its block gives only where `accept` gives `.closed`, which a test handler of `Net` does after the connections it chose to give: `listen` then stops accepting, waits for the connections it already took to be served, and returns. In a run that `smith --watch` stops, every read of a connection gives `.closed` from then on, so a kept connection that waits for its next request is closed at once, and the run ends when the requests it has read are answered.

- **One connection at a time.** `listen` listens on the port at every address of the machine, takes a connection, serves the requests it sends one after another, and takes the next connection when it ends. For each request it runs the block once, with `request` giving that request and `send` taking its response, so `routes` answers it.
- **A closed listener ends the serving.** When `accept` gives `.closed`, `listen` takes no more connections, runs each connection it took, in a task of its own on Linux, to its end, and returns what the block gives when nothing asks it. Another error of `accept` is passed over, as before. A test gives `listen` a handler of `Net` that makes the connections, reads each a request, and keeps what `write` was given, and reads it after `listen` has returned, with no socket opened.
- **A request is read by [`std.http1`](http1.md),** its head of at most 16384 bytes and its body of at most a megabyte, whether the body has a length or comes in chunks, and a body that is not UTF-8 is refused. The path and the query of the target are the parts of `Request`.
- **A response is written whole.** Its status line has the reason of the status, and its headers are those the block gave, none of which is `content-type`, `content-length`, `connection`, or `transfer-encoding`, as [A header](message.md#a-header) says. Then comes the `content-type` of its payload, when it has one, and the `content-length`, which is the size of the payload, or 0 for a `headers_only`, so every response, with no body or with one, says where it ends, with the one length.
- **A request that is refused is answered 400 and the connection is closed.** That is every request `std.http1` refuses, a body that is too long or not UTF-8, and one the connection ends in the middle of, which is closed with nothing said. The next connection is served.
- **A connection is kept** for the next request of `HTTP/1.1` unless the request says `connection: close`, and of `HTTP/1.0` only if it says `connection: keep-alive`, as [`std.http1`](http1.md#answering-a-request-of-http10) says. A client that sent the next request before it had the response to this one has it answered with `connection: close`, and the connection is closed, which is a response a client of HTTP/1.1 is ready for and sends the rest again.
- **A port that cannot be listened on ends the program.** The error is written to the standard error and the status is 1, as a write the system refuses ends a program, since nothing can be served. A connection that cannot be taken is passed over.

## The parts of a request

A request is the method, the path and the query apart, the headers, and the body.

```
struct Request {
  method: Method
  path: str
  query: str
  headers: List[(str, str)]
  body: str
}

enum Response {
  headers_only: HeadersOnly
  with_body: WithBody
}

struct HeadersOnly {
  status: 100..600
  headers: List[(HeaderName, HeaderValue)]
}

struct WithBody {
  status: 100..600
  headers: List[(HeaderName, HeaderValue)]
  body: Payload
  has_body: status >= 200 and status != 204 and status != 304
}
```

`Method`, `HeaderName`, `HeaderValue`, and `Payload` are of [`std.message`](message.md), which `std.fetch` imports too. A request whose method is not one of the cases of `Method` is answered 501.

A response with a body is a `with_body`, whose `Payload` says its own type and length. HTTP says a response of status 1xx, 204, or 304 has no body, so a `WithBody` of one is refused where it is written, and a response of such a status is a `headers_only`. A proof field `has_body` says it, as [A struct that holds a proof](../language/proof-fields.md) describes. `Response.with_body(WithBody(status: 204, headers: [], body: text("x")))` is refused: "cannot prove `has_body` of `WithBody`", while the same with status 200 is built. `status(r)` is the status of either case, and `body_text(r)` is its body as `str` (or `""` for a `headers_only` or non-UTF-8 body).

## Testing without sockets

`dispatch` runs an `Http`-handled block against a single in-memory request and returns the `Response` it sent (or a 500 `headers_only` response if none was sent), without opening a socket.

```
fn body_text(r: Response) -> str <Alloc>

fn dispatch[T](
  method: Method,
  path: str,
  app: fn() -> T <Http>;
  query: str = "",
  headers: List[(str, str)] = [],
  body: str = "",
) -> Response <Alloc>
  requires Discard[T]
```

```
use std.http (body_text, dispatch, status)

resp = dispatch(.post, "/api/notes", body: "\{\"title\":\"Hello\"\}") { app() }
try expect { status(resp) == 200 }
try expect { contains(body_text(resp), "Hello") }
```

## Server-Sent Events

`sse` registers a streaming `text/event-stream` endpoint at a path under `with routes()`, and the `Sse` effect streams frames over the connection.

```
struct SseEvent {
  event: Option[str]
  id: Option[str]
  data: str
  retry_ms: Option[Nat]
}

enum SseStatus {
  sent
  closed
}

effect Sse {
  fn sse_send(event: SseEvent) -> SseStatus
  fn sse_comment(text: str) -> SseStatus
}

fn sse(path: str, handler: fn(last_event_id: Option[str])) <Routing, Alloc>
fn format_sse_event(event: SseEvent) -> Result[str, str] <Alloc>
fn format_sse_comment(text: str) -> str <Alloc>
```

- **Protocol safety by construction.** `format_sse_event` rejects any CR (`\r`) or LF (`\n`) in `event` or `id` so header or frame injection is impossible. Multi-line `data` is split on `\r\n`, `\n`, or `\r` into `data: <line>\n` lines and terminated by `\n\n`. `format_sse_comment` splits line breaks onto `: <line>\n` lines terminated by `\n\n`. Passing an invalid event to `sse_send` writes nothing and returns `.closed`.
- **Routing and `Last-Event-ID`.** `sse(path, handler)` answers non-`GET` requests to `path` with `405`. For `GET`, it reads the `Last-Event-ID` header (case-insensitively) and calls `handler(last_event_id)`. Guards such as `with bearer(check)` apply to `sse` routes written after them just like other routes.
- **Synchronous chunked streaming and per-event arena safety.** `listen` handles `Sse` alongside `Http`. On the first `sse_send` or `sse_comment`, `listen` writes `HTTP/1.1 200 OK` with `content-type: text/event-stream`, `cache-control: no-cache`, `transfer-encoding: chunked`, and `connection: close`, then writes each formatted frame immediately as an HTTP/1.1 chunk and writes the terminating `0\r\n\r\n` chunk when `handler` returns. Because each write completes synchronously without retaining pointers to the event, a long-lived handler can wrap each tick in `with arena()` so per-event memory is released immediately and memory stays O(1). When the peer disconnects, `sse_send` and `sse_comment` return `.closed` cleanly.
- **Testing SSE without sockets.** `capture_sse` handles `Sse` in memory, recording every valid event, comment, ordered `SseFrame`, and formatted wire string into `CapturedSse[T]`, and accepts an optional `close_after: Option[Nat]` to simulate peer disconnect after `n` frames. Composing `capture_sse` around `dispatch` tests `sse` routes end to end with no sockets.

```
enum SseFrame {
  event: SseEvent
  comment: str
}

struct CapturedSse[T] {
  value: T
  events: List[SseEvent]
  comments: List[str]
  frames: List[SseFrame]
  wire: List[str]
  closed: bool
}

fn capture_sse[T](
  body: fn() -> T <Sse>;
  close_after: Option[Nat] = .none,
) -> CapturedSse[T] <Alloc>
```

## A header

A header of a response is a name and a value, and each is a type that holds only what may be written, as [`std.message`](message.md#a-header) says: a `HeaderName` and a `HeaderValue`, made by `header_name` and `header_value` from texts written out and by `check_name` and `check_value` from texts known when the program runs.

```
use std.message (HeaderName, HeaderValue, header_name, header_value)

fn page_headers() -> List[(HeaderName, HeaderValue)] <Alloc> {
  [(header_name("Cache-Control"), header_value("no-store"))]
}
```

`content-type` and `content-length` are not a header of a response: the body gives them, so `header_name("Content-Type")` is refused where it is written, as are `connection` and `transfer-encoding`, which `listen` writes. A response whose body is a `text`, a `json`, an `html`, a `form`, or `bytes` has the type that maker says.

A status is a `100..600`, so `HeadersOnly(status: 0, headers: [])` is refused where it is written, as every number outside its range is.

`route_match(pattern, path)` gives `.some` of each part of the path that a `:name` part of the pattern stands at, as a `Part` of the name and the text, when the pattern and the path have the same number of parts and each part that does not begin with `:` is the same, and `.none` when they do not. `route_match("/users/:id", "/users/7")` is one `Part`, `id` with `7`, and `/users` does not fit it. `query_parts("a=1&b=&c")` gives `a` with `1`, `b` with the empty text, and `c` with the empty text: the members are the pieces between `&`, each cut at its first `=`, and a piece with nothing in it is no member. For percent-encoding, percent-decoding, and `application/x-www-form-urlencoded` query or form parsing, see [`std.url`](url.md). A part is read as the type of its parameter by [`from_text`](text.md#reading-a-value-from-a-text).

`Params` is what `Describe` is told of the struct of a function's parameters: `Describe[Args].describe(mut p)` of `mut p = no_params()` has each parameter by its name, in order, with `body` true for a struct, an enum, a list, or a tuple, or an `Option` of one, and false for every other. `reading(params, path, query, body)` is a `Reader` of the request, and `FromRequest[Args].from_request(reading(...))` is `Args` read from it: the parameters are offered in order as the fields of a struct, each that the request has a part for, in the path before the query, and the one of the body with the whole body, so that a parameter the request has no part for is `.none` for an `Option`, its default, or `missing` with its name. A part that is not read as its type is the error of `from_text`, with the name of the parameter as the path, and a body that is not JSON of the type, or has more after it, is the error of the JSON reader.

## The forms

| Written | Is |
| --- | --- |
| `with routes()` | A server whose routes are the lines that follow |
| `get("/users/:id", user)` | `user` answers `GET` of that path, with `id` read from it |
| `post`, `put`, `patch`, `delete` | The same for each method |
| `fn f(new: NewUser)` | A parameter read from the body, as JSON |
| `fn f(text: str, limit: u64 = 20)` | Parameters read from the query |
| `-> T`, `-> ()` | Status 200 with `T` as JSON, and 204 |
| `-> Html`, `-> Text`, `-> Redirect` | A page, a text, and a redirect |
| `impl Respond[T]` | How a type of the program's own answers |
| `-> Result[T, E]` | `.err(e)` is the status `Status` gives for `e`, with `e` as JSON |
| `with bearer(check)` | The routes after it, reached only with a token `check` accepts, with `Identity` answered for them |
| `caller()` | Who sent the request, in a function that carries `Identity` |
| `at("/mcp") { ... }` | What asks for messages, put at a path |
| `sse("/events", handler)` | A `GET` Server-Sent Events route passing `Last-Event-ID` to `handler` |
| `sse_send(event)`, `sse_comment(text)` | Sends an SSE event or comment through `Sse`, giving `.sent` or `.closed` |
| `capture_sse(close_after: .some(n)) { ... }` | Handles `Sse` in memory without sockets, recording frames and optionally simulating disconnect |
| `dispatch(.get, "/users/1") { app() }` | Dispatches an in-memory request and returns its `Response` |
| `body_text(resp)` | Extracts a `Response` body as `str` (or `""`) |
