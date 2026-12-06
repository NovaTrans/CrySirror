// SPDX-License-Identifier: MPL-2.0
// Offline coverage tool. Reads installed assemblies as metadata without running them.
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using Mono.Cecil;

internal static class MonoIcallSurvey
{
    static IEnumerable<TypeDefinition> Types(IEnumerable<TypeDefinition> roots)
    {
        foreach (var type in roots)
        {
            yield return type;
            foreach (var nested in Types(type.NestedTypes))
                yield return nested;
        }
    }

    static bool Engine(string name)
    {
        return name == "UnityEngine" || name.StartsWith("UnityEngine.", StringComparison.Ordinal);
    }

    // CLR intrinsics can implement a method with IL or replace a body-less
    // method. Keep this inventory independent of the UnityEngine bindings.
    static int ClrProfile(string directory)
    {
        var counts = new SortedDictionary<string, int>();
        foreach (var name in new[] { "mscorlib", "System", "System.Core", "System.Xml" })
        {
            var file = Path.Combine(directory, name + ".dll");
            if (!File.Exists(file))
                continue;
            using (var assembly = AssemblyDefinition.ReadAssembly(file))
            {
                foreach (var type in Types(assembly.MainModule.Types))
                foreach (var method in type.Methods)
                {
                    string kind = ClrImplementation(method);
                    string group = name + "\t" + kind;
                    counts[group] = counts.ContainsKey(group) ? counts[group] + 1 : 1;
                    Console.WriteLine(group + "\t" + method.FullName);
                }
            }
        }
        foreach (var item in counts)
            Console.Error.WriteLine(item.Key + "\t" + item.Value);
        return counts.Count == 0 ? 1 : 0;
    }

    static string ClrImplementation(MethodDefinition method)
    {
        if (method.IsAbstract) return "abstract";
        if (method.IsPInvokeImpl) return "pinvoke";
        if (method.IsInternalCall) return "internal-call";
        if (method.IsRuntime) return "runtime";
        if (!method.HasBody) return "no-body";
        var ops = method.Body.Instructions.Where(i => i.OpCode.Code != Mono.Cecil.Cil.Code.Nop).ToArray();
        if (ops.Length >= 2 && ops[ops.Length - 1].OpCode.Code == Mono.Cecil.Cil.Code.Throw)
        {
            var create = ops[ops.Length - 2];
            var ctor = create.Operand as MethodReference;
            if (create.OpCode.Code == Mono.Cecil.Cil.Code.Newobj && ctor != null
                && ops.Take(ops.Length - 2).All(i => i.OpCode.Code == Mono.Cecil.Cil.Code.Ldstr))
            {
                var error = ctor.DeclaringType.FullName;
                if (error == "System.NotImplementedException") return "throws-not-implemented";
                if (error == "System.PlatformNotSupportedException") return "throws-platform-not-supported";
                if (error == "System.NotSupportedException") return "throws-not-supported";
            }
        }
        return "cil";
    }

    static bool PublicType(TypeDefinition type)
    {
        return type.IsNested ? type.IsNestedPublic && PublicType(type.DeclaringType) : type.IsPublic;
    }

    // One row per MethodDef. Properties/events are represented by their
    // accessors; fields, type forwarders and packages are not counted here.
    // Implementation is the reference assembly's shape, not a CrySirror result.
    static int Signatures(IEnumerable<string> files)
    {
        Console.WriteLine("assembly\tmvid\ttoken\tpublic\tinstance\tgeneric_arity\timplementation\tsignature");
        int assemblies = 0;
        foreach (var file in files.OrderBy(path => path, StringComparer.Ordinal))
        {
            using (var assembly = AssemblyDefinition.ReadAssembly(file))
            {
                assemblies++;
                foreach (var type in Types(assembly.MainModule.Types))
                foreach (var method in type.Methods)
                    Console.WriteLine(string.Join("\t", new[] {
                        assembly.Name.FullName, method.Module.Mvid.ToString(),
                        method.MetadataToken.ToInt32().ToString("X8"),
                        method.IsPublic && PublicType(type) ? "yes" : "no",
                        method.HasThis ? "yes" : "no", method.GenericParameters.Count.ToString(),
                        ClrImplementation(method), method.FullName,
                    }));
            }
        }
        return assemblies == 0 ? 1 : 0;
    }

    static int Main(string[] args)
    {
        if (args.Length == 2 && args[0] == "--called-signatures")
        {
            using (var assembly = AssemblyDefinition.ReadAssembly(args[1]))
            {
                var references = Types(assembly.MainModule.Types)
                    .SelectMany(type => type.Methods).Where(method => method.HasBody)
                    .SelectMany(method => method.Body.Instructions)
                    .Select(instruction => instruction.Operand).OfType<MethodReference>()
                    .Select(method => method.FullName).Distinct().OrderBy(name => name, StringComparer.Ordinal);
                foreach (var reference in references)
                    Console.WriteLine(reference);
            }
            return 0;
        }
        if (args.Length == 2 && args[1] == "--engine-signatures")
            return Signatures(Directory.GetFiles(Path.GetFullPath(args[0]), "UnityEngine*.dll")
                .Where(file => Engine(Path.GetFileNameWithoutExtension(file))));
        if (args.Length >= 2 && args[0] == "--assembly-signatures")
            return Signatures(args.Skip(1));
        if (args.Length == 2 && args[1] == "--clr-profile")
            return ClrProfile(Path.GetFullPath(args[0]));
        if (args.Length < 3)
        {
            Console.Error.WriteLine("MonoIcallSurvey MANAGED_DIR UNBOUND_REPORT ROOT_ASSEMBLY [...] | --engine-modules; or MANAGED_DIR --clr-profile | --engine-signatures; or --assembly-signatures ASSEMBLY [...]; or MANAGED_DIR --referenced-icalls ROOT_ASSEMBLY [...]");
            return 2;
        }
        var directory = Path.GetFullPath(args[0]);
        bool exactReferences = args[1] == "--referenced-icalls";
        var unbound = new HashSet<string>(exactReferences ? new string[0] : File.ReadAllLines(args[1]), StringComparer.Ordinal);
        using (var resolver = new DefaultAssemblyResolver())
        {
            resolver.AddSearchDirectory(directory);
            bool declarations = args.Length == 3 && args[2] == "--engine-modules";
            var roots = new HashSet<string>(declarations
                ? Directory.GetFiles(directory, "UnityEngine*.dll").Select(Path.GetFileNameWithoutExtension).Where(Engine)
                : args.Skip(2), StringComparer.OrdinalIgnoreCase);
            var queue = new Queue<MethodDefinition>();
            var seen = new HashSet<string>();
            var calls = new SortedSet<string>(StringComparer.Ordinal);
            var unknown = new SortedSet<string>(StringComparer.Ordinal);
            var exact = new SortedSet<string>(StringComparer.Ordinal);
            foreach (var root in roots)
            {
                var assembly = resolver.Resolve(AssemblyNameReference.Parse(root));
                foreach (var type in Types(assembly.MainModule.Types))
                    foreach (var method in type.Methods)
                        queue.Enqueue(method);
            }
            while (queue.Count > 0)
            {
                var method = queue.Dequeue();
                if (!seen.Add(method.Module.Mvid + "/" + method.MetadataToken.ToInt32()))
                    continue;
                if (method.IsInternalCall && !method.IsAbstract && !method.IsRuntime && !method.HasBody && Engine(method.Module.Assembly.Name.Name))
                {
                    if (exactReferences)
                        exact.Add(method.Module.Mvid + "\t" + method.MetadataToken.ToInt32().ToString("X8") + "\t" + method.FullName);
                    else
                        calls.Add(method.DeclaringType.FullName + "::" + method.Name + "/" + method.Parameters.Count);
                    continue;
                }
                if (declarations || !method.HasBody)
                    continue;
                foreach (var instruction in method.Body.Instructions)
                {
                    var reference = instruction.Operand as MethodReference;
                    if (reference == null)
                        continue;
                    var owner = reference.DeclaringType.GetElementType();
                    var assemblyRef = owner.Scope as AssemblyNameReference;
                    var assembly = assemblyRef == null ? method.Module.Assembly.Name.Name : assemblyRef.Name;
                    if (!roots.Contains(assembly) && !Engine(assembly))
                        continue;
                    try
                    {
                        var target = reference.Resolve();
                        if (target == null)
                            unknown.Add(reference.FullName);
                        else
                            queue.Enqueue(target);
                    }
                    catch (AssemblyResolutionException)
                    {
                        unknown.Add(reference.FullName);
                    }
                }
            }
            if (exactReferences)
            {
                Console.WriteLine("mvid\ttoken\tsignature");
                foreach (var item in exact) Console.WriteLine(item);
                foreach (var item in unknown) Console.Error.WriteLine("unresolved\t" + item);
                Console.Error.WriteLine("Referenced internal-call MethodDefs: " + exact.Count + ", unresolved references: " + unknown.Count);
                return 0;
            }
            foreach (var call in calls)
                Console.WriteLine((unbound.Contains(call) ? "unbound" : "registered") + "\t" + call);
            foreach (var reference in unknown)
                Console.Error.WriteLine("unresolved\t" + reference);
            Console.Error.WriteLine((declarations ? "Declared" : "Referenced") + " call signatures: " + calls.Count
                + ", unbound: " + calls.Count(unbound.Contains) + ", unresolved references: " + unknown.Count);
            return 0;
        }
    }
}
