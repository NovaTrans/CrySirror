# CrySirror .NET

The default library reads ECMA-335 metadata and evaluates constant initializers.
The `managed-runtime` Cargo feature adds `crysirror_dotnet::clr` for explicit
managed execution. Unity and CM3D2 metadata readers can use the default library
without linking the interpreter.

## Runtime source

The owner's three Downloads archives contain 56 numbered chunks of
`unity-clr-0.2.0-dev.36-runtime-source-stored.zip`. Reassembled size
5,870,040,768 bytes, SHA-256
`f25aa390a03a7f25ba56b6f3664b45e88eceeb102bb22b881ace00a81c1d9e5a`.
The Rust execution core, std-only CLI, target configuration and source notices
live in [clr](clr). The workspace builds the runtime with Rust 2024. Unity
Mono field signatures in the StandAloneSig table are retained as typed metadata.

The delivery's [progress](dev36/DEV36_PROGRESS.md), [open clauses](dev36/DEV36_NEXT_WORK.md) and archived `DEV36_SCOPE.json`
record 31 verified clauses and 131 open clauses in the original non-JIT scope.
These are the author's historical acceptance results. The full original test
corpus, reference toolchains, previous versions and compiled tools remain in
the download. The focused workspace suite uses the author's small managed test
assemblies and includes their C# sources.

## Portable DLL components

A game CLR domain resolves registered native imports using the caller's
ECMA-335 ImplMap library, entry point and signature. DLL names are compared
case-insensitively with an optional Windows suffix. Export names are exact.
`Runtime::register_native_component` installs additional Rust scalar exports
in one domain. The CLR also links validated IL2CPP import wrappers through
`Runtime::bind_component_i32`. The bundled libOni exports include `MakePhase`,
`GetGroupFromPhase`, `GetFlagsFromPhase` and `GetMaxSystemConcurrency`.
The processor count uses the host’s available parallelism for a Windows
processor group. Phase operations accept the original
32-bit enum parameter in the shipped Obi assembly. Other plugin functions
require their own implementations. The standalone CLR keeps its existing
native import policy.

## Managed base library

Standalone and embedded CLR domains share implementations for weak references,
conditional weak tables, reference tuples, packed bit arrays, Unicode
normalization and Base64. Both domains implement the classic `Nullable<T>`
value operations and `Nullable.Compare`, `Equals` and `GetUnderlyingType`.
The fixture checks boxing, missing values, the open generic type, and
comparison and equality supplied by a managed struct.
The embedded domain also dispatches managed arrays,
sorted collections, encodings, bit conversion, decimal arithmetic, TimeSpan,
GC controls and synchronous MemoryStream operations to the core runtime.
Member signatures and host capabilities still determine which calls can run.

The heap is generational. Every mutable access path (`get_mut`,
`replace_data`, native mirror write-back) is a write barrier that adds an
old object to a remembered set. A minor collection marks only objects
allocated since the last collection, from the VM roots, registered roots and
remembered objects. It reclaims the unreachable ones and promotes the rest.
Weak targets, ephemeron entries, GC handles, pinned objects, finalizable
objects and loader-owned values survive a minor collection, so weak clearing
and finalization keep full-collection semantics. At interpreter safe points
a minor collection runs after 65,536 young objects or 64 MiB of young payload.
A full collection runs when the old generation doubled since the last full
one (objects, or payload from 256 MiB), and always for `GC.Collect`; GC
stress runs a minor then a full collection. Arrays of primitive or
reference-free value types (the runtime records element types as arrays are
created) are not traced, and reclaimed storage is freed on a worker thread
when native threads exist.

`CRYSIRROR_CLR_METHOD_PROFILE=<file>` records per-method call counts and
inclusive/self wall time of interpreted frames and writes the table, sorted
by self time, when the domain is dropped.

Hosts construct
and enumerate `Queue<T>`, `Stack<T>` and `HashSet<T>` through
`Runtime::new_collection`/`collection_values`, and DateTime/TimeSpan and
Version values through `new_time_value`/`time_value_parts`/
`datetime_utc_ticks` and `parse_version`/`version_string`.

The [managed fixture](tests/fixtures/ManagedFoundation.cs) exercises target
replacement and collection, weak table key removal, packed bits, endianness,
malformed Base64, UTF-8 fallback, Unicode normalization, tuple access,
overflow, ordered collection duplicates, overlapping array copies and stream
lifetime. The [CLR regression](clr/tests/managed_foundation.rs) executes the
same IL in both host profiles. It also checks that a rejected MemoryStream
allocation preserves the previous capacity. To exercise assembly identity
with installed Mono profile metadata as well, use a profile directory
containing `mscorlib.dll`, `System.dll` and `System.Core.dll`.

```sh
CLR_REFERENCE_PROFILE=/path/to/mono/4.5 cargo test --release -p crysirror-clr --test managed_foundation -- --include-ignored
```

The [sequence and exception fixture](tests/fixtures/ManagedSequences.cs)
compares lazy and indexed iteration, disposal on early return and on a
throwing callback, grouping, joins, aggregation and sequence ordering.
It also exercises the integer compare/exchange used by compiled C# iterators,
bitwise floating-point compare/exchange, volatile storage, and exception
messages and chains. The [runner](clr/tests/managed_sequences.rs) invokes
the same assembly in both CLR modes, under GC stress, and with installed
Mono framework metadata. Its CIL references 39 distinct Enumerable overloads
across 34 operator names and 13 Interlocked overloads. These counts describe
the fixture. It can be run alongside the foundation suite by
adding `--test managed_sequences` before `--` in the command above.

## Execution

```sh
cargo build --release -p crysirror-clr --bin crysirror-clr
target/release/crysirror-clr inspect path/to/Managed/Assembly-CSharp.dll
target/release/crysirror-clr invoke path/to/Managed/Assembly-CSharp.dll --no-probe TYPE STATIC_METHOD
cargo test --release -p crysirror-dotnet --features managed-runtime
```

The CLR CLI operates on local files. The Unity managed-domain command accepts
an installed `*_Data` directory, including an `smb://` or `nfs://` source
through CrySirror's read-only network providers. With no method argument it
prepares the dependency graph. With an explicit static method it executes that
method in the local interpreter. The command uses the assembly's IL and
accepts integer method arguments.

```sh
cargo build --release -p crysirror-unity --features managed-cli --bin crysirror-unity-managed
target/release/crysirror-unity-managed path/to/Game_Data
target/release/crysirror-unity-managed path/to/Game_Data Namespace.Type Method 1 2
```

For an engine session, enable
`crysirror-unity/managed-runtime` and call
`crysirror_unity::managed_runtime::load_script_domain` on an asset worker with
the game's scoped opener. It loads IL and resolves exact assembly identities
within the selected Managed directory. The host supplies resource limits and
drives execution. `unity::TestHost` binds the original project's fixture only.
Running a player scene also requires object deserialization, lifecycle dispatch
and UnityEngine native bindings. For supported IL2CPP methods the
[independent Rust frontend](../crysirror-il2cpp/README.md) translates the installed native body and registers checked CIL
with `Runtime::define_scalar_il`. These methods execute through regular
`Runtime::invoke` and remain private to the guest domain.

## Workspace verification

On macOS arm64, the release build passed the two metadata tests, eight dev36
Unity bridge tests and two scoped assembly-loader tests. In the installed
Unity 2018.2.21f1 AI-Syoujyo Data folder, the managed-domain command loaded
80 assemblies and invoked the original `AIProject.MathExtension.IsInsideRange`
method. Arguments `5 2 7` returned 1 and `8 2 7` returned 0.
The scope here is execution of a real game method, before scene startup.

A loopback NFSv3 export containing the author's two generated fixture DLLs
returned 579 from `Fixtures.UnityCases.RunManagedOnly` through the same binary.
The temporary SMB test servers did not complete negotiation or authentication
with the existing SMB client. A read from an actual SMB game share remains
unverified. Windows x64 passed a release cross-check of the managed-runtime
library; execution was tested on macOS only.
