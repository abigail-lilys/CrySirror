// SPDX-License-Identifier: MPL-2.0
// Build with mcs -r:<Mono.Cecil.dll> CoreClrCallSurvey.cs
// Pass a Unity CoreCLR Managed directory. stdout is calls.tsv, stderr is the pointer field list.
using System;
using System.IO;
using System.Linq;
using Mono.Cecil;
using Mono.Cecil.Cil;

internal static class CoreClrCallSurvey
{
    static bool PointerTable(TypeReference type)
    {
        return type.FullName.EndsWith("_BindingsFunctionPointers/NativeFunctionPtrs", StringComparison.Ordinal);
    }

    static void Scan(ModuleDefinition module)
    {
        string prefix = module.Name + "\t" + module.Mvid + "\t";
        foreach (var type in module.GetTypes())
        {
            if (PointerTable(type))
                foreach (var field in type.Fields)
                    Console.Error.WriteLine(prefix + field.MetadataToken.ToUInt32().ToString("X8") + "\t" + field.FullName);

            foreach (var method in type.Methods)
            {
                string key = prefix + method.MetadataToken.ToUInt32().ToString("X8") + "\t";
                if (!method.HasBody)
                {
                    if (method.IsInternalCall || method.IsPInvokeImpl)
                        Console.WriteLine(key + (method.IsInternalCall ? "icall" : "pinvoke") +
                                          "\t" + method.FullName + "\t-\t-\t-");
                    continue;
                }
                foreach (var call in method.Body.Instructions.Where(i => i.OpCode == OpCodes.Calli))
                {
                    var load = call.Previous;
                    var field = load?.Operand as FieldReference;
                    bool table = field != null && load.OpCode == OpCodes.Ldfld &&
                                 PointerTable(field.DeclaringType) && load.Previous != null &&
                                 load.Previous.OpCode == OpCodes.Ldsfld;
                    string token = field == null ? "-" : field.MetadataToken.ToUInt32().ToString("X8");
                    Console.WriteLine(key + (table ? "table" : "unrelated") + "\t" + method.FullName +
                                      "\t" + token + "\t" + call.Operand + "\t" + call.Next?.OpCode);
                }
            }
        }
    }

    static int Main(string[] args)
    {
        if (args.Length != 1 || !Directory.Exists(args[0]))
        {
            Console.Error.WriteLine("Usage: CoreClrCallSurvey <Managed directory>");
            return 2;
        }
        Console.WriteLine("module\tmvid\ttoken\tkind\tname\tfield\tcall\ttail");
        foreach (var file in Directory.GetFiles(args[0], "*.dll").OrderBy(x => x))
            using (var assembly = AssemblyDefinition.ReadAssembly(file))
                Scan(assembly.MainModule);
        return 0;
    }
}
