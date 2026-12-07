# CrySirror Win32

This Rust 2024 workspace crate supplies shared Win32 compatibility services in
**adopt** mode. RGSS is its first caller. Each script worker owns an Internet
object table and last-error slot. DLL lookup, HTTP handle lifetime, response
cursors and header queries are independent of the Ruby VM. The adapter owns
Ruby argument conversion and writable buffer checks. The player owns input,
windowing, storage and exact-origin HTTP grants.

## Source

- The built-in DLL and shim table in `src/dll.rs` adapts
  [retrowin32's DLL registry types](https://github.com/evmar/retrowin32/blob/7c9243072755da54054bcaa9e1351371af638ded/win32/system/src/dll.rs)
  and [WinINet export table](https://github.com/evmar/retrowin32/blob/7c9243072755da54054bcaa9e1351371af638ded/win32/dll/wininet/src/builtin.rs).
  Each entry describes a reviewed guest binding. RGSS looks up an export by
  ANSI name and checks its argument and return forms.
- The HTTP object kinds, parent validation and failure-to-last-error mechanism in
  `src/wininet.rs` adapt [MWEMU's Windows HTTP implementation](https://github.com/mwemuorg/mwemu/blob/4f711ac4bb8993fda8b8b3c644b6c4dcf3382604/crates/libmwemu/src/api/windows/libraries/http.rs).
  CrySirror supplies the transport, reads, queries, resource limits and cleanup.
  The [retrowin32 license](licenses/retrowin32-Apache-2.0.txt) and
  [MWEMU license](licenses/mwemu-Apache-2.0.txt) accompany these adaptations.

## Current surface

The registry has 155 exports. Against retrowin32’s 663 non-test shims, 149 have a matching local registration and six entries are local extensions. The [inventory](exports.tsv) records upstream wrapper names, raw PE symbols and ordinals, RVAs, x86 return stack cleanup, argument offsets and local binding signatures. Its registration column tracks names; behavior evidence is kept separately. Previously supported USER32 calls
continue to use RGSS's existing host services. Six synchronous ANSI WinINet
functions and `GetLastError` are available through the RGSS bridge.
`InternetOpenA` accepts direct and default access without explicit proxies.
`InternetConnectA` reserves an HTTP connection handle.
`InternetOpenUrlA` issues a GET on a session, using the player's existing
`play --allow-http-origin ORIGIN` transport capability. Without a matching
grant the call returns zero and sets error 5. Hosts with no HTTP service
return error 50. Session shutdown releases dependent handles.
`HttpQueryInfoA` supports content length, content type and status, including
buffer-size queries and numeric conversion. `InternetReadFile` copies binary
data into the caller's buffer and reports the byte count, including zero at EOF.

This profile covers script-level imports. PE loading, guest CPU execution,
WinHTTP, wide-character WinINet exports, proxy settings, asynchronous WinINet callbacks
and the HttpOpenRequest/HttpSendRequest family are outside its coverage.

The kernel and user libraries also expose signed RECT operations, UTC and local
FILETIME conversion, DOS timestamps, millisecond uptime, a 10 MHz performance
counter, thread-local storage, interlocked LONG increment/decrement, MulDiv,
ANSI and UTF-16 string lengths and SetLastError. Millisecond uptime starts
at guest worker creation. The counter and both tick APIs share that monotonic
clock. System and local time read the wall clock. The current RGSS execution
path owns one worker per VM. The worker performs each interlocked read/modify/write without yielding;
the operand can be a writable Ruby buffer or a guest address. Win32 TLS indices belong to a guest
process and values are keyed by guest thread.

RECT semantics adapt the pinned [retrowin32 USER32 rectangle module](https://github.com/evmar/retrowin32/blob/7c9243072755da54054bcaa9e1351371af638ded/win32/dll/user32/src/rect.rs).
The UTC epoch, exclusive rectangle edges, TLS last-error clearing and
current-bias local conversion follow Microsoft's
[FILETIME](https://learn.microsoft.com/en-us/windows/win32/api/timezoneapi/nf-timezoneapi-filetimetosystemtime),
[PtInRect](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-ptinrect),
[TlsGetValue](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-tlsgetvalue)
and [LocalFileTimeToFileTime](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-localfiletimetofiletime)
contracts.

## ADVAPI32 registry

The ten upstream registry imports share one guest registry. Keys and individual
values persist in the game's save capability. Volatile keys belong to the
worker session. The Japanese RGSS profile translates ANSI string values and
names using CP932 and accepts UTF-16LE for wide imports. Registry calls return
their own status. Persistent saves, value sizes, short buffers, merged class
keys, and access rights have two-process player fixtures.

The current profile has a single user and a single 32-bit registry view.
Performance providers, custom security descriptors, symbolic links, backup
privileges and inherited process handles remain unsupported. The key and value
lookup is case-insensitive. The guest maps its sole user to HKU\.Default.
Class lookup follows the documented [HKCR merge](https://learn.microsoft.com/en-us/windows/win32/sysinfo/merged-view-of-hkey-classes-root).

## KERNEL32 code-page metadata

The Japanese RGSS guest uses code page 932 for ANSI and OEM calls. The six
metadata and lead-byte functions use the same table. The legacy page metadata
was checked against the 68 binary headers in [Wine 10.0 NLS](https://github.com/wine-mirror/wine/tree/wine-10.0/nls).
UTF-7 and UTF-8 have separate metadata. Numeric validity refers to this
guest's installed tables. String conversion imports are tracked separately in
the inventory. The upstream wrapper for IsDBCSLeadByteEx reversed the parameters.
Guest scripts use Microsoft's [CodePage, TestChar ABI](https://learn.microsoft.com/en-us/windows/win32/api/winnls/nf-winnls-isdbcsleadbyteex).

The [behavior table](behavior.tsv) locates service methods, caller paths and
observable assertions for the registered exports. Earlier families have
[dated fixture and original-game results](../../docs/validation/rgss-win32-2026-12-07.md).

## Private virtual memory and CRT pointers

Each RGSS worker owns an independent x86 private address space. The allocator
reserves at 64 KiB granularity and commits 4 KiB pages. Each virtual page costs
two bytes of protection metadata. Its data backing is allocated on first
nonzero write and released on decommit, region release or worker teardown.
The guest range fits below 2 GiB. A reservation does not allocate a native
mapping or an executable host address.

VirtualQuery exposes the x86 28-byte MEMORY_BASIC_INFORMATION layout.
VirtualProtect and both pointer probes use the same committed-page state.
Guard faults clear the guard on the first access. The byte-oriented UCRT and
VCRuntime exports use this same storage, including for unaligned transfers
across page boundaries. Ruby-owned buffers also work as sources or outputs.
Declare a discarded return for writes to a Ruby-owned destination. Integer
pointer returns identify guest addresses.

The current adapter reports CRT memory faults through the script error path.
The existing rectangle, time, counter, CPINFO, interlocked and string-length imports also accept guest addresses.
Guest CPU execution, guest SEH delivery, mapped sections, special reservation
flags and hardware cache policy are outside this private-page
profile. The [native x86 reference fixture](tests/reference/private_pages.c)
checks observable effects against a Windows installation with both CRT DLLs.

VirtualLock gives each pinned 4 KiB guest page its own non-executable host
mapping. Reads and writes use that mapping until unlock, decommit, release or
teardown. The desktop host wires it into physical RAM. The per-worker limit is
256 guest pages (1 MiB of guest data); larger host pages and host lock quotas
can reduce the available count. Repeated locks preserve one lock per page.
Hosts without anonymous page wiring return ERROR_NOT_SUPPORTED.

## Reproduce

```sh
cargo test --release --locked -p crysirror-win32
cargo build --release --locked -p crysirror-desktop --bin crysirror
python3 crates/crysirror-rgss/tests/fixtures/wininet_replay.py target/release/crysirror
python3 -B crates/crysirror-rgss/tests/fixtures/win32_system_replay.py target/release/crysirror
python3 -B crates/crysirror-rgss/tests/fixtures/win32_registry_replay.py target/release/crysirror
python3 -B crates/crysirror-rgss/tests/fixtures/win32_nls_replay.py target/release/crysirror
python3 -B crates/crysirror-rgss/tests/fixtures/win32_memory_replay.py target/release/crysirror
python3 crates/crysirror-win32/tools/inventory.py --check target/win32-validation/retrowin32-source.tar.gz
```

The replay generates XP, VX and Ace projects, launches each with and without a
grant, checks guest buffers and error codes, and verifies which requests reached
a loopback server.

## Guest heaps and movable handles

Each guest VM owns a process heap and can create private heaps. Eight-byte
aligned allocations use the same virtual address space as the CRT byte
functions. Fixed-capacity heaps report exhaustion. Reallocation preserves the
old block on failure, including in-place-only requests. HeapWalk emits the
28-byte x86 entry. Compaction can return committed pages to a reservation.
The heap-generated out-of-memory exception surfaces at the RGSS bridge;
executing a native structured exception handler requires a guest CPU path.

Global and local objects share the process heap. A movable object's handle
survives growth, discard and reallocation. Locks, owner lookup and shared
handle information are visible to the caller. Handle metadata and page
ownership are scoped to one worker. Tests use the public script bridge and
inspect the bytes through the CRT and Win32 calls.

## Win32 string and shell path calls

The four copy/append imports accept both guest addresses and RGSS buffers.
ANSI operations preserve the byte representation. The W copy preserves native
UTF-16 code units. The signed lstrcpynA count follows Win32's effective 32-bit
unsigned count. A P return copies a NUL-terminated byte string into Ruby. An
L return uses the destination guest address; Ruby-managed buffers currently
support P and V returns. Exposing the long-lived address of a Ruby string
would require shared backing with its object lifetime.

PathRemoveFileSpecA mutates the original ANSI path. Its logic distinguishes
a CP932 trail byte from a backslash and handles drive, UNC and device prefix
rules. It performs no filesystem I/O. The validation fixture can compare the
ANSI path results with Wine 10's kernelbase path test table.

The [pinned COM vtables](com-vtables.tsv) record interface member slots,
forwarded targets and upstream trap entries. The generator resolves each
pointer from the actual PE vtable and checks it against the pinned source.
Its optional `--verify-i686-cc i686-w64-mingw32-gcc` check compares each slot
against independent DirectX C declarations. These tables document guest ABI;
COM execution and behavior require runtime verification.

## Process and CRT environments

A worker starts with a private LOCALAPPDATA location. RGSS ENV and the Win32
set/get calls share a case-insensitive UTF-16 store. Ruby assignments preserve
their original bytes for the Ruby caller. Win32 A calls and the narrow
environment block use the Japanese guest's Windows code page 932. W calls
preserve UTF-16 code units. Each returned Win32 block has an independent
lifetime in the guest process heap.

The first resolved UCRT import attaches the dynamic CRT and copies the current
environment. The guest can follow or change the actual 32-bit pointers from
`__p__environ`. Each narrow entry has its own guest allocation. Drive settings
are omitted. The initial array survives reassignment of the current pointer.
See the [UCRT initialization source](https://github.com/huangqinjin/ucrt/blob/master/internal/initialization.cpp)
and [environment construction](https://github.com/huangqinjin/ucrt/blob/master/env/environment_initialization.cpp).

The packed conversion pages derive from
[Microsoft's WindowsBestFit 932 data](https://www.unicode.org/Public/MAPPINGS/VENDORS/MICSFT/WindowsBestFit/bestfit932.txt)
under the [Unicode data license](licenses/Unicode-3.0.txt). To reproduce the
table check against an independent Wine 10.0 c_932.nls:

```sh
python3 -B crates/crysirror-win32/tools/cp932_tables.py   --check --reference-nls /path/to/c_932.nls /path/to/bestfit932.txt
python3 -B crates/crysirror-rgss/tests/fixtures/win32_memory_replay.py   target/release/crysirror --probe environment
```

## Ordinary disk file handles

The disk service resolves existing files inside the guest's save and asset
roots. The RGSS profile starts in the game root of drive C. Legacy ANSI opens
accept read, write and read/write access. Sharing is checked in both directions
against live opens. Reads use bounded positioned transfers and preserve each
handle's own cursor. Guest buffers can straddle virtual pages. SetFilePointer
and GetFileSize carry the high DWORD. SetEndOfFile publishes changed bytes to
private save storage atomically; open CrySirror handles see the updated file.
Private writes currently have the RGSS 32 MiB transaction limit. Synchronous
CreateFileA/W accept five creation dispositions, generic read/write, individual
data/append and basic attribute access, default security, and ordinary,
random- or sequential-access flags. Create-new is exclusive at the filesystem
provider. Missing directories fail. The private save root can mirror existing
asset directories. CloseHandle releases both disk and kernel event handles.

ReadFile/WriteFile support current and explicit 64-bit positions on these
synchronous handles. The x86 OVERLAPPED carries a completion status, byte
count and optional guest event. FlushFileBuffers synchronizes published save
files through scoped storage. NtReadFile shares the disk read path, returns
NTSTATUS and fills the x86 IO_STATUS_BLOCK without changing Win32 last error.
Asynchronous handles, guest APC delivery, non-default security, general device
and pipe I/O, and sharing enforcement across guest processes still need work.

The [Windows reference executable](tests/reference/files.c) exercises the same
file-handle sequence. The [player fixture](../crysirror-rgss/tests/fixtures/win32_files_probe.rb)
also checks the save overlay against Ruby File and the unmodified installation.

## Kernel events and waiting

Named opens share state while each handle owns a separate reference. Manual
reset releases all eligible waiters, auto reset consumes a signal for one,
and a pulse only releases eligible waits registered at that moment. Wait-any
selects the lowest ready index. Wait-all consumes no auto-reset signals
until its entire set is ready. The guest worker yields to the host scheduler
during timed and infinite waits. This path currently supports waits on event
objects. Thread, process, mutex and general file-object waits are outstanding.

See the [native event fixture](tests/reference/events.c) and the
[RGSS completion and wait probe](../crysirror-rgss/tests/fixtures/win32_events_probe.rb).


## Windows profiles

The eight pinned kernel32 profile entry points use the private file namespace
and the same application registry as RegSetValueEx. File-backed profiles
support CP932 and BOM-tagged UTF-16LE, UTF-16BE and UTF-8. Key/section lists,
integer conversion, caller-owned WCHAR buffers, updates and deletion all use
the same document. Writes replace the private file atomically. Open Win32 file
handles observe its new contents. Bare filenames resolve below the guest
Windows directory. RGSS retains its historical bare Game.ini game-root alias.

Named mappings support section values, per-key entries and defaults under the
guest HKLM IniFileMapping tree. USR and SYS address the guest registry. An @
prefix disables file fallback; ! writes through to the file and restores the
old registry value if the file update fails. Registry-backed enumeration,
deleting whole mapped sections, # logon initialization, and a prepopulated
Windows system hive remain outside this profile. Registered-name counts
include these explicitly scoped functions.

## DOS directories and path resolution

The guest starts at `C:\`. Each worker has its own current directory. Relative
Win32 opens, explicitly relative INI files and Ruby File operations share it.
A bare RGSS `Game.ini` addresses the game root. Other bare profile filenames
address the private Windows directory. Directory creation and removal write
only to the client's save storage. Original asset directories are protected.
The mounted profile has one fixed drive and virtual Windows and System32
directories. Full path expansion is lexical, including for unmounted DOS drives
and UNC names. ANSI uses CP932 and wide paths use UTF-16 code units. Requesting
a filename address requires guest-addressable output storage when a filename
exists. Non-null creation security descriptors do not have a host ACL mapping.
