using System; using System.IO; using System.Linq; using Mono.Cecil;
class P {
  static string Kind(TypeReference t) {
    switch (t.FullName) {
      case "System.Void": return "void"; case "System.Boolean": return "bool";
      case "System.Byte": case "System.SByte": case "System.Int16": case "System.UInt16": case "System.Char": case "System.Int32": case "System.UInt32": return "i32";
      case "System.Int64": case "System.UInt64": return "i64";
      case "System.Single": return "f32"; case "System.Double": return "f64";
      case "System.IntPtr": case "System.UIntPtr": return "nint";
    }
    if (t.IsPointer) return "nint";
    if (t.IsArray || t.FullName == "System.String" || t.FullName == "System.Object") return "ref";
    TypeDefinition d = null; try { d = t.Resolve(); } catch {}
    if (d == null) return "unknown";
    if (d.IsEnum) { var u = d.Fields.First(f => !f.IsStatic).FieldType; return Kind(u); }
    if (d.IsValueType) return "struct";
    return "ref";
  }
  static void Main(string[] a) {
    foreach (var f in Directory.GetFiles(a[0], "UnityEngine*.dll")) {
      ModuleDefinition m; try { m = ModuleDefinition.ReadModule(f, new ReaderParameters { AssemblyResolver = Res(a[0]) }); } catch { continue; }
      foreach (var t in m.GetTypes()) foreach (var me in t.Methods) {
        if (!me.IsInternalCall) continue;
        Console.WriteLine(t.FullName + "::" + me.Name + "\t" + me.Parameters.Count + "\t" + (me.IsStatic ? "static" : "inst") + "\t" + Kind(me.ReturnType));
      }
    }
  }
  static DefaultAssemblyResolver Res(string dir) { var r = new DefaultAssemblyResolver(); r.AddSearchDirectory(dir); return r; }
}
