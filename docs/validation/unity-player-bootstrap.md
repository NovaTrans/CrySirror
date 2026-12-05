# Standalone Unity player bootstrap on macOS arm64

Validated on 2026-12-02 using the desktop release executable. The game
installations and synthetic player fixture remained outside the repository.
Each headless run used its own scratch state directory.

    cargo build --release --locked -p crysirror-desktop --bin crysirror
    ./target/release/crysirror play ~/Downloads/game-illusion-Room-Girl \
      --headless --no-audio --frames 3 --data-dir /tmp/crysirror-room-qa

## Mono execution

A locally generated Windows Unity-format fixture contains an ordered scene
list, two static initialization callbacks and one active component. Its C#
script checks the following sequence through the desktop entry point.

1. The BeforeSceneLoad callback initializes the phase.
2. The component constructor defaults Speed to 1. Awake sees the serialized
   value 7.5 and the product name from app.info.
3. OnEnable executes before the AfterSceneLoad callback.
4. Start runs once. Updates on the same instance observe frame numbers 1 and 2.
   The final desktop diagnostics report frame 3.

The fixture has no renderer. The headless run verifies script state and frame
scheduling. Installed CoreModule calls independently verified Application and
Time in Unity 2017.4, 2018.2 and 2019.4. SceneUtility recovered the original
ordered build paths for AI-Syoujyo (10), EmotionCreators (30) and
KoikatsuSunshine (17), including out-of-range and missing-name returns.
All game reads used the client asset capability. This run used local storage.

## Room Girl, Unity 2020.3.33f1, IL2CPP v27

The desktop player reads Assets/Illusion/Scene/Init.unity with four
GameObjects and five MonoBehaviours. The initialization manifest includes
28 entries. Eighteen bind to MethodDefs with file-backed executable RVAs.
The ten remaining declarations refer to three Sirenix assemblies absent from
the shipped metadata. In startup order the first retained callback is
Unity.Collections.xxHash3.Initialize, MethodDef 0x060000be, GameAssembly.dll
RVA 0x2792a50. The release player completed this callback. Its first call at RVA
0x2792a64 enters the v27 metadata resolver. The initializer references ten
usage slots covering four TypeInfo, two method definitions and four closed
generic methods. Tests found the original Hash64 and Hash128 targets
(0x060000bf and 0x060000c0) in the two corresponding static fields
(0x040001f8 and 0x040001f9). Repeated initialization preserved both bindings.
This executes the portable Burst managed fallback with native compilation
disabled. The initializer registers the hash functions. These assertions do
not exercise their hash bodies.

The next phase-2 callback, `$BurstDirectCallInitializer.Initialize` (token
0x060000ee, RVA 0x2790680), invoked five static constructors. Each passed its
two original method handles and its delegate type to `CompileILPPMethod`.
With compilation disabled, this path assigns `IntPtr.Zero` to each of the
five deferred-compilation fields. The release test distinguished a written
zero from an uninitialized field, checked the neighboring fields and repeated
the callback. Changing the final constructor's target in a test copy caused
the plan to be rejected before field publication.

A separate conditional-call regression substitutes a test caller in an
in-memory copy of the HDRP image. The first call skipped publication, the
second resolved the original TypeInfo and the third retained its identity.
The ordinary native call translator also recognizes the v27 metadata resolver
outside the Burst sequences. The desktop player completed HDRP's
`XRSystem.XRSystemInit`, including its six metadata references and
`GraphicsSettings.get_currentRenderPipeline` (CoreModule RVA 0x1a23d60).
The original Windows quality level 0 and the graphics default reference
`globalgamemanagers.assets` object 3878, named `RoomGirl HDRenderPipelineAsset`.
Its MonoScript at path ID 454 identifies its HDRP type. The desktop host had
zero XR displays. An installed-code regression registered two test displays,
checked disableLegacyRenderer, sRGB and texture layout on both, and checked
the list after removing a display. Redirecting one setter to a different
setter in a test copy rejected the initializer before publication.

The next retained callback is `Assembly-CSharp!RG.Setup.Initialize`
(MethodDef 0x06001e08). Its seven metadata usages include
`MessagePack.IFormatterResolver[]`. At RVA 0xd30a28 the translator resolves
the class of `RG.Setup`, reads its one-byte static field
`_registeredSerializer` (FieldDef 0x0400267d) at offset zero and links the
original class constructor. Its static storage belongs to the loaded domain.

Installed-code tests called the original `TriangleNet.Behavior.NoExact`
setter and getter and observed independent Boolean values in two domains.
The original `ADV.BackLog` class constructor initialized its two Int32
fields to 100 and 2, including when the second getter ran first. The
managed CLI also invoked Unity CoreModule's
`UnityEngine.Rendering.OnDemandRendering.get_renderFrameInterval` and
returned the constructor's original value of 1.

Two direct calls in the original installation ran the complete static
constructors of `MessagePack.Resolvers.GeneratedResolver` (Assembly-CSharp)
and `MessagePack.Resolvers.StaticCompositeResolver` (MessagePack). The
first published its concrete object into its interface-typed static field.
The second assigned its `formatters` and `resolvers` fields to zero-length
arrays of `IMessagePackFormatter` and `IFormatterResolver` respectively,
then published the instance. Calling the constructor explicitly a second
time replaced the object and preserved each closed array's identity. A
separate in-memory fixture shortened this constructor to isolate allocation,
default field values and same-thread initialization reentry. No files in
the installation were changed.

The final unmodified desktop run completed XR startup and stopped while
translating `RG.Setup.Initialize` at RVA 0xd30aaa (method offset 0xea).
The original caller supplies the class of `IFormatterResolver[]` and
length 2 to the generated allocator thunk at RVA 0x384520. The frontend
does not yet link this general array allocation. `RG.Setup.Initialize`
therefore did not execute and the retail player did not produce a frame.

The local release managed CLI and the installed-data domain test resolved
`System.Array.CombineHashCodes` from mscorlib (MethodDef 0x0600039c, RVA
0x1863790) and translated its multiply, XOR and return to CIL. Inputs (7, 11)
and (-1, 0) produced 236 and -33. A third invocation tested 32-bit overflow.
The test checked that all three calls shared one compiled method.
`Unity.Collections.CollectionHelper.AssumePositive(41)` returned 41 and added
one entry to that same domain. The two scalar calls and the
initializer each have one cached entry. No retail frame was rendered.

## Independent IL2CPP loader

The desktop adapter and managed-method CLI both use the owned Rust
`crysirror_il2cpp::LoadedModule` API. The release tests use local originals:

```sh
export ROOM_GIRL_ROOT="$HOME/Downloads/game-illusion-Room-Girl"
export ROOM_GIRL_DATA="$ROOM_GIRL_ROOT/RoomGirl_Data"
export AMANATSU_ROOT="$HOME/Downloads/game-甘夏ろけーしょん"
cargo test --release --locked --offline -p crysirror-il2cpp --features runtime --lib -- --include-ignored
```

The i386 regression loads a generated Windows PE32 image with v27 metadata
through the same owned module API. A cdecl wrapper pushes two arguments,
invokes a second MethodDef by `E8`, cleans up the stack and adds seven to the
result. Tests check reversed inputs, signed overflow and two separately cached
methods. Additional instruction fixtures execute a fifth stack argument on
i386 and AMD64, signed and unsigned comparisons, and narrow boolean arguments.
A generated standalone player fixture then ran through the desktop
`crysirror play` entry point. Its startup callback in PE32 called a second
translated MethodDef. At frame 3 the player reported one startup callback,
two compiled native methods and zero scene scripts. The available installed
IL2CPP game images used for these runs are AMD64.

An additional PE32 regression uses equal MethodDef tokens in two different
assemblies and confirms that the call reaches the callee in the other image.
Giving two callees the same native address makes the call ambiguous and the
loader rejects it.

The release IL2CPP suite passed all 58 tests with the installed-data
tests enabled. Both individually tested installed Burst initializers also returned successfully
when invoked individually through the managed-method CLI.

AmanatsuLocation's Unity 6000.0.65f1 v31 metadata and native image resolve
the hash method as token 0x06000d03, RVA 0x22e1760. Its own Assembly-CSharp
accessory visibility method resolves as token 0x06001d6a, RVA 0x8c0a70.
Inputs (1, 4), (12, 8) and (0, -1) produced 5, 12 and -1. These are
method executions through the generic loader. The Amanatsu-specific game
adapter has a separate startup path. The initial Samabake Scramble run stopped
at its metadata header. The later player-directory validation below covers
that installation.

## Installed Mono player runs

Each row is the first error from the same final release executable, before
completion of the first frame.

| Installed player | Initialization callback | First unavailable operation |
| --- | --- | --- |
| AI-Syoujyo, 2018.2.21f1 | Sirenix.Utilities.UnityVersion.EnsureLoaded | System.String.Split |
| EmotionCreators, 2017.4.24f1 | Sirenix.Serialization.UnitySerializationInitializer.InitializeRuntime | System.String.Equals |
| KoikatsuSunshine, 2019.4.9f1 | AssetBundleManager.InitializeBeforeSceneLoad | System.String.IsNullOrEmpty |

AI-Syoujyo and StudioNEOV2 share an installation. The AI-Syoujyo run selected
AI-Syoujyo.exe explicitly. No retail title screen was reached.

## Downloads regression, December 2

A recursive scan found nine standalone player data directories with
`globalgamemanagers`. The extra Koikatu and CharaStudio players both ship
Unity 5.6.2f1 in the EmotionCreators installation. StudioNEOV2 shares the
AI-Syoujyo installation. Each Windows player executable was passed to
`crysirror play` as the installation selector, with a separate scratch
data directory, headless display and muted audio.

The installed Mono assemblies were also used to call the scene graph directly.
The regression checks a rooted lookup, inactive children, the serialized sibling
order, parent and component identity, rename followed by another lookup, and
a nonzero instance ID. Typed local scene PPtrs resolve through preallocated
wrappers before field restore, including forward references between scripts.
External PPtrs and a component with no supported wrapper produce diagnostics.

The Sunshine UnityFS manifest contains 366 bundle names, zero variants, and
109 direct dependency entries. The CRC of the uncompressed data was
`c269e777`, independently reproduced with zlib. A test embedded the retail
bundle between an unrelated prefix and suffix and checked both matching and
mismatched CRCs. Another test called the retail managed LoadFromFile and
LoadAsset<T> wrappers, queried the manifest, and exercised both values of
Unload's destroy argument. Runtime materialization here covers the manifest
class. Other asset classes have their own loaders and are not established by
this test.

The display test submitted three ordered color clears to the release desktop
renderer. Its 1280×720 capture had green, red, red and blue quadrants. A second
isolated scene used StudioNEOV2 level2 Camera #2728 and produced RGBA
(0,164,116,255) at all four corners. Neither image is an installed game's
title screen.

The December 2 desktop build used each executable as the selector, with a
three-frame limit. The eight entries assigned to the generic Unity adapter
all returned an error before completing that run:

| Player | Last observed call chain |
| --- | --- |
| AI-Syoujyo and StudioNEOV2 | First scene, component #5, AIProject.InitializeScene.Awake → System.Array.Empty |
| EmotionCreators | First scene, component #7, InitScene.Awake → System.Array.Empty |
| CharaStudio and Koikatu | Sirenix.Serialization.UnitySerializationInitializer.InitializeRuntime → System.Linq.Enumerable.Any |
| KoikatsuSunshine | GameSetup.Setup.InitializeBeforeSceneLoad → UnityEngine.Application.get_platform, after AssetBundleManager initialization |
| RoomGirl | RG.Setup.Initialize → MessagePack → Regex → TimeSpan static constructor, unsupported 8-byte value-type field TimeSpan.Zero at RVA 0x1b545fe |
| SamabakeScramble | IL2CPP metadata header rejected before assembly execution |

AmanatsuLocation ran three frames through its dedicated adapter. The generic
runtime did not reach a retail title in this matrix. Separate targeted tests
executed Sunshine's original UniRx GetOrAddComponent, including reuse,
Awake, and OnDestroy when the scene was unloaded. IL2CPP passed 62 release
tests including installed-image tests for nonempty reference arrays, managed
resolver identity after collection, LINQ Concat/ToArray and cached string
literals. The game-profile CLR startup suite passed six tests.

## Installed player follow-up

The Windows Unity 2021.3.33f1 v29 reader was identified from the metadata
loader in the installed Samabake Scramble player. Its directory yields 112
images, 19,319 types and 116,995 methods. The installed-image test resolves
original corlib types and invokes the native body of Array.CombineHashCodes
through the Rust domain. With arguments 7 and 11 it returns 236. The domain
also resolves a generated reference assignment and its inline GC barrier in
the original BehaviorManager.DomainReset and GlobalVariables.DomainReset.
The test uses the installed PE and metadata together. No game binary, metadata, key or transformed file is
distributed.

For RoomGirl v27, an installed-body test executes the Regex static constructor
up to publication of DefaultMatchTimeout. It distinguishes absent AppDomain
data, a boxed TimeSpan and an invalid value, and checks the managed exception
and initialization state after a failure. A separate run of the full installed constructor
allocated LinkedList<CachedCodeEntry>, published it in Regex.livecode, set
cacheSize to 15 and retained the same list on repeated initialization. Tests
checked all five fields and refused to store a LinkedList<Action> in that slot.
The installed Regex instance allocation also zeroed its 4-byte options enum,
8-byte TimeSpan and eight reference fields. A nested Bounds struct occupied
24 bytes. A struct containing a managed reference produced a diagnostic with
the responsible field path. The release IL2CPP suite passed 79 tests with
the installed cases enabled. At RVA 0x132c552 the original MessagePack
initializer uses a 32-bit LEA with a cleared scalar base to form the value
8. The lifter preserves the low 32 bits of this addition, including wraparound.

The game-profile CLR suite passed 16 release tests. The installed Mono
string-hash cases cover two different corlib algorithms, including UTF-16
surrogates and embedded NULs. Mono startup includes the player's mscorlib.dll and System.Core.dll when
present. The Koikatu 3.5 System.Core defines HashSet<T> itself. A managed
custom attribute referencing that exact identity resolves to the execution
type. Removing the TypeDef in a detached copy makes resolution fail. An installed YS_Assist test calls the
original network-selection method with an empty domain network view and
with synthetic interfaces of different address lengths. It selects the first
six-byte address. The Unity domain supplies an offline view. Each of three
installed YS_Assist.CreateUUID methods produced 32 distinct lowercase UUIDs
with version 4 and the RFC variant. The same assemblies ran their original
alphanumeric string generator with lengths 0, 1, 16 and 32 through the CLR's
OS-backed random number provider. File and directory operations were also
executed with a separate writable UserData root and read-only installed files.

The installed Sunshine ResourceManager linked-list cache reused a removed
node with its new value. Its DelegateList invoked two managed handlers in
registration order, skipped the removed handler and invoked none after clear.

The installed Samabake MagicaPhysicsManager.Init and SimpleInputManager.Init
both tailcall one reference-shared body for CreateSingleton<T>.InitMember.
The test pre-populates both closed classes, then executes their original
callbacks in order. Each clears its own two rooted references and Boolean
flag. Mismatched type and native target checks reject the operation.

### Guest native DLL exports

The CLR resolves a registered Rust component by the guest ImplMap library,
entry point and supported ABI. The installed KoikatsuSunshine Obi.dll declares
163 native imports. Three particle phase exports were checked against the
installed libOni.dll and exercised from managed code. The Samabake version
exports 147 symbols. Its three phase functions have the same masked integer
instructions as the corresponding Sunshine functions. MakePhase keeps the
low 24 bits of the group and ORs the supplied flags. GetGroupFromPhase
and GetFlagsFromPhase separate those fields. The tests include a flags argument
with a low bit set, signed values, a mismatched ABI and isolation between CLR
domains.

The scanned plugin directories contain lib_burst_generated.dll, libOni.dll,
ProResWrapper.dll, ProResToolbox.dll and, in the separate Amanatsu installation,
abci.dll. The three phase exports cover no solver or collision operations.
The four ProRes wrapper exports are Create, AddAudioSamples, AddVideoFrame
and Close. They and the native Alembic importer are outside this export test.

The original Samabake AMD64 P/Invoke wrappers for the three phase operations
resolved through the same per-domain component table as the Sunshine CIL
imports. Altered-library and malformed-wrapper checks used detached memory
copies. A fourth export, GetMaxSystemConcurrency, reads the count initialized
from GetNativeSystemInfo in both DLLs (Sunshine read RVA 0x4e1d0, Samabake
0x59e60). The Rust implementation snapshots the host's available parallelism,
bounded to one Win64 processor group, with a minimum of one. Samabake's
zero-argument P/Invoke wrapper at 0x2748a00 also returned that count.

### Scene construction and installed content

The Unity 5.6 Windows monolithic MonoBehaviour constructor in the inspected
Koikatu player is an internal call returning immediately (RVA 0x828730).
The 2019.4 managed constructor invokes its base constructor. The adapter
checks the version and original method before supplying the former behavior.
The Sunshine GameObject hide flag setter applies its seven-bit value to the
object's components including Transform. Child GameObjects have their own
flags. The original active-object query excludes objects with the corresponding
hide bit.

CharaStudio Studio.Info.dicBoneInfo is an ordinary public
Dictionary<int, BoneInfo>. The scene loader now preserves the constructed
dictionary and consumes no scene bytes for this field. An array of those
dictionaries is also outside the scene format. A managed component fixture
initializes a dictionary, an array of dictionaries and a jagged array in its
constructor. Its Awake observes those values and a scene integer, a signed
enum containing an unnamed value and an unsigned enum with all bits set.
The next installed component reached after Studio.Info was the UI
GraphicRaycaster. The CLR enum representation and Unity LayerMask restore
allow this component to finish deserializing. This matches the
[Unity serialization rule for dictionaries](https://docs.unity3d.com/es/current/ScriptReference/SerializeField.html).

The local Koikatu bonus player constructs its base path from Application.dataPath
and /../abdata/. AssetBundleManager.Initialize passes the name abdata to
ManifestAdd, which calls LoadFromFile on the concatenation. This installation
contains add50 and add53, but the requested abdata/abdata file is absent.
The original script subsequently invokes LoadAsset on the null bundle at
ManifestAdd +IL_0056. The path evidence is specific to this installed bonus
directory.


The original Manager.GameSystem save/load methods wrote and read the guest's
own user-info format in a temporary directory. The AI-Syoujyo and StudioNEOV2
scripts produced three lines. EmotionCreators wrote four lines including its
restore code. The Windows line endings and fields reloaded by the script were
checked separately for each assembly. Unity's game-domain XML reader also
read Language = 0 from the installed UTF-16 setup.xml when explicitly placed
in the isolated save root. External entities and out-of-scope paths remained
unavailable.

The RoomGirl v27 installed-code regression executes the prefix of
`MessagePackSerializerOptions..cctor` through its first static field store and
write barrier. The test supplies a return at that boundary. The published
`Regex` retained option 8, the original default timeout of −10,000 ticks and a
capture count of one. After CLR collection it matched an assembly identity
with version, culture and public key token, and rejected a version-only
string. The registered `IsMatch(string)` overload returned false for a guest
literal and raised `ArgumentNullException` for a null input. A second
installed-code test allocated the closed `HashSet<string>` used immediately
afterwards. Its empty bucket and slot arrays were null references after GC.
Substitution of a type parameter belonging to another owner was rejected.
The IL2CPP release library suite passed all 81 tests with the RoomGirl,
SamabakeScramble and Amanatsu installations available.

On 2026-12-03 an installed-code test ran the entire unmodified
`MessagePackSerializerOptions..cctor`. The static field at offset 8 held
the populated set after collection. Both original type-name literals were
already members, so inserting either again returned false. Inserting null
returned true once and false on repetition. A redirected native entry failed
registration validation. The source generic context uses slots 0 and 2 for
`EqualityComparer<T>.Default` and the comparer-taking constructor, and slot 14
for `AddIfNotPresent`.

A separate fixture executed the original beginning of the
`MessagePackSecurity` instance constructor through its base constructor
call. Its `MaximumObjectGraphDepth` store set only the supplied receiver
to 2,147,483,647. A second receiver remained at zero, and a null receiver
raised `NullReferenceException`. Allocating the serializer options preserved
its inline two-byte `Nullable<Boolean>` field. The security fixture stops
before allocation of the fallback comparer. The original fallback static
initializer allocates the delegate at 0x123ff67, binds the closure method
`<.cctor>b__7_0` (MethodDef 0x060000d7) at 0x123ff83, and would pass it to
`Lazy<MethodInfo>` at 0x123ffa4. The latter two calls were identified from
metadata and the caller's instructions. The desktop run stopped at allocation.

The release IL2CPP suite passed 83 tests including the installed fixtures,
with none ignored. A separate shared CLR test verified two distinct strings
with equal contents, case sensitivity, null insertion, type rejection and
reuse of one default comparer by two independent sets.

### Desktop release outcome

The normal release executable selected each player by its Windows executable
and used headless, muted output, a three-frame limit and a fresh data root
per player. The first errors after the changes were:

| Installed player | Confirmed stopping point |
| --- | --- |
| AI-Syoujyo and StudioNEOV2 | Manager.Sound.Awake requests the original master AudioMixerController. The AssetBundle reader locates it, but cannot materialize Unity class 241. |
| EmotionCreators | A fresh writable root has no UserData/setup.xml. In a separate run populated with only the installed setup.xml, XML reading succeeds and the next error is System.WeakReference..ctor in Manager.GameSystem.Awake. |
| CharaStudio | Studio.Info and the GraphicRaycaster deserialize. Component #20, the Image on Image Background, needs its serialized MaskableGraphic.CullStateChangedEvent. |
| Koikatu bonus player | The installed base AssetBundle manifest is absent, as detailed above. |
| KoikatsuSunshine | GameSetup.Setup.InitializeBeforeSceneLoad needs ScriptableObject.CreateScriptableObjectInstanceFromType. |
| RoomGirl | The complete serializer-options initializer resolves, including the regex and both set insertions. The first release error is now in ObjectFallbackEqualityComparer..cctor at RVA 0x123ff67. Its TypeInfo selects `System.Func<System.Reflection.MethodInfo>`, whose MulticastDelegate base requires an inherited delegate layout. The player completed 0 of 3 frames. |
| SamabakeScramble | After BehaviorDesigner and MagicaCloth initialization, Unity.Collections enters AllocatorManager's class initializer. The native lifter stops on the 16-bit stack store `mov word ptr [rsp+0x38], cx` at RVA 0x2e281e9. |

All eight generic Unity players stopped before three frames completed. The
separate Amanatsu adapter ran three frames in Logo. The component tests and
the reachable methods above establish no retail title screen.
