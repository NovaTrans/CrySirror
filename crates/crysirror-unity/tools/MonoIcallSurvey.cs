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

    static int Main(string[] args)
    {
        if (args.Length == 2 && args[1] == "--clr-profile")
            return ClrProfile(Path.GetFullPath(args[0]));
        if (args.Length < 3)
        {
            Console.Error.WriteLine("MonoIcallSurvey MANAGED_DIR UNBOUND_REPORT ROOT_ASSEMBLY [...] | --engine-modules; or MANAGED_DIR --clr-profile");
            return 2;
        }
        var directory = Path.GetFullPath(args[0]);
        var unbound = new HashSet<string>(File.ReadAllLines(args[1]), StringComparer.Ordinal);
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
