#!/bin/sh
# SPDX-License-Identifier: MPL-2.0
# Exercise the exact checked-in guest images on the reference runtimes.
set -eu
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
cat > "$out/probe.runtimeconfig.json" <<'JSON'
{"runtimeOptions":{"tfm":"net8.0","framework":{"name":"Microsoft.NETCore.App","version":"8.0.0"}}}
JSON
for probe in HalfBitConverter BitConverterScalars BitOperationsProbe Base64Buffers BinaryPrimitivesProbe StandardFormatProbe Utf8Scalars Utf8Guid GuidMembers AsciiProbe HashCodeProbe IeeeMath IntegralMath ModuleIdentity MarshalLayouts; do
    cp "$here/$probe.dll.bytes" "$out/$probe.dll"
    dotnet exec --runtimeconfig "$out/probe.runtimeconfig.json" "$out/$probe.dll"
    echo "$probe passed on CoreCLR"
done
for probe in SerializedArrayTypes EnumComparerSerialization; do
    cp "$here/$probe.exe.bytes" "$out/$probe.exe"
    mono "$out/$probe.exe"
    dotnet exec --runtimeconfig "$out/probe.runtimeconfig.json" "$out/$probe.exe"
    echo "$probe passed on Mono and CoreCLR"
done
cp "$here/FileStreamMode.exe.bytes" "$out/FileStreamMode.exe"
mono "$out/FileStreamMode.exe" "$out/mono.dat" mono
dotnet exec --runtimeconfig "$out/probe.runtimeconfig.json" "$out/FileStreamMode.exe" "$out/core.dat" core
cp "$here/XmlSettingsFile.exe.bytes" "$out/XmlSettingsFile.exe"
mono "$out/XmlSettingsFile.exe" "$out/mono.xml"
dotnet exec --runtimeconfig "$out/probe.runtimeconfig.json" "$out/XmlSettingsFile.exe" "$out/core.xml"
cmp "$out/mono.xml" "$out/core.xml"
echo "FileStreamMode and XmlSettingsFile passed on Mono and CoreCLR"
cp "$here/FixedFieldSizes.exe.bytes" "$out/FixedFieldSizes.exe"
mono "$out/FixedFieldSizes.exe" > "$out/fixed-mono"
dotnet exec --runtimeconfig "$out/probe.runtimeconfig.json" "$out/FixedFieldSizes.exe" > "$out/fixed-core"
test "$(tr '\n' ' ' < "$out/fixed-mono")" = "134001132 10002008 22002020 20004016 264002262 8004004 4002002 "
test "$(tr '\n' ' ' < "$out/fixed-core")" = "134001132 10002008 22002020 20004016 264002262 -1 -1 "
cp "$here/UtfTranscoding.dll.bytes" "$out/UtfTranscoding.dll"
test "$(dotnet exec --runtimeconfig "$out/probe.runtimeconfig.json" "$out/UtfTranscoding.dll")" = "-4736161705300205223"
cp "$here/FileMove.exe.bytes" "$out/FileMove.exe"
mono "$out/FileMove.exe" "$out/mono-move"
dotnet exec --runtimeconfig "$out/probe.runtimeconfig.json" "$out/FileMove.exe" "$out/core-move"
cp "$here/FileReplace.dll.bytes" "$out/FileReplace.dll"
dotnet exec --runtimeconfig "$out/probe.runtimeconfig.json" "$out/FileReplace.dll" "$out/core-replace"
cp "$here/DirectoryMutation.exe.bytes" "$out/DirectoryMutation.exe"
mono "$out/DirectoryMutation.exe" "$out/mono-dir"
dotnet exec --runtimeconfig "$out/probe.runtimeconfig.json" "$out/DirectoryMutation.exe" "$out/core-dir"
cp "$here/RoundDouble.exe.bytes" "$out/RoundDouble.exe"
cp "$here/RoundSingle.dll.bytes" "$out/RoundSingle.dll"
test "$(mono "$out/RoundDouble.exe")" = "-2311452540596053843"
test "$(dotnet exec --runtimeconfig "$out/probe.runtimeconfig.json" "$out/RoundDouble.exe")" = "4816416507362241116"
test "$(dotnet exec --runtimeconfig "$out/probe.runtimeconfig.json" "$out/RoundSingle.dll")" = "1841038166434408676"
cp "$here/FloatingFunctions.dll.bytes" "$out/FloatingFunctions.dll"
dotnet exec --runtimeconfig "$out/probe.runtimeconfig.json" "$out/FloatingFunctions.dll" > "$out/floating.tsv"
# The bitwise reference table was recorded with Apple Silicon CoreCLR 8.0.5.
# The Rust comparison separately allows four ULPs for platform libm functions.
if [ "$(uname -s)/$(uname -m)" = Darwin/arm64 ]; then
    cmp "$out/floating.tsv" "$here/FloatingFunctions.coreclr.tsv"
fi
cp "$here/RuneProbe.dll.bytes" "$out/RuneProbe.dll"
dotnet exec --runtimeconfig "$out/probe.runtimeconfig.json" "$out/RuneProbe.dll" > "$out/rune"
test "$(tr '\n' ' ' < "$out/rune")" = "4499465212094178295 -7439609385396597883 2745715672993283391 -3475864460718278831 6468443331985749788 "
cp "$here/RuneEnumerator.dll.bytes" "$out/RuneEnumerator.dll"
test "$(dotnet exec --runtimeconfig "$out/probe.runtimeconfig.json" "$out/RuneEnumerator.dll")" = "2255947125857473707"
cp "$here/ArrayBufferProfiles.exe.bytes" "$out/ArrayBufferProfiles.exe"
mono "$out/ArrayBufferProfiles.exe"
dotnet exec --runtimeconfig "$out/probe.runtimeconfig.json" "$out/ArrayBufferProfiles.exe" core
cp "$here/BufferMemory.exe.bytes" "$out/BufferMemory.exe"
mono "$out/BufferMemory.exe"
dotnet exec --runtimeconfig "$out/probe.runtimeconfig.json" "$out/BufferMemory.exe"
echo "ArrayBufferProfiles and BufferMemory passed on Mono and CoreCLR"
cp "$here/IndexRanges.dll.bytes" "$out/IndexRanges.dll"
dotnet exec --runtimeconfig "$out/probe.runtimeconfig.json" "$out/IndexRanges.dll" > "$out/index-ranges"
test "$(tr '\n' ' ' < "$out/index-ranges")" = "0 0 "
cp "$here/HostGuestThrow.exe.bytes" "$out/HostGuestThrow.exe"
dotnet exec --runtimeconfig "$out/probe.runtimeconfig.json" "$out/HostGuestThrow.exe"
mono "$out/HostGuestThrow.exe"
