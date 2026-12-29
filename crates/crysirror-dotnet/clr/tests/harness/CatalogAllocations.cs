// SPDX-License-Identifier: MPL-2.0
using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Linq;
using System.Collections.Generic;

public static class CatalogAllocations {
    struct Marker { public int Count; public object Parent; }
    sealed class Record {
        public Marker Tag;
        public int[] Items;
        public static int Calls;
        public Record(bool fail) {
            if (Tag.Count != 0 || Tag.Parent != null || Items != null)
                throw new Exception("leaked fields");
            Calls++;
            Items = new int[] { Calls };
            if (fail) throw new InvalidOperationException();
        }
    }
    sealed class WithFinalizer {
        public static int Retired;
        public int N;
        ~WithFinalizer() { Retired += N; }
    }
    static void AllocateFinalizers() {
        for (int i = 1; i <= 3; i++) new WithFinalizer { N = i };
    }
    public static int Fields() {
        Record.Calls = 0;
        Record a = new Record(false);
        a.Tag.Count = 42;
        a.Tag.Parent = a;
        try { new Record(true); return 1; } catch (InvalidOperationException) {}
        Record b = new Record(false);
        if (a == b || a.Items == b.Items || a.Items[0] != 1 || b.Items[0] != 3) return 2;
        if (b.Tag.Count != 0 || b.Tag.Parent != null || a.Tag.Parent != a) return 3;
        WithFinalizer.Retired = 0;
        AllocateFinalizers();
        GC.Collect();
        GC.WaitForPendingFinalizers();
        return WithFinalizer.Retired == 6 ? 0 : 4;
    }
    public static int Bytes() {
        var bytes = new byte[1048581];
        bytes[0] = 255;
        bytes[1048575] = 42;
        bytes[1048576] = 128;
        bytes[1048580] = 201;
        var stream = new MemoryStream(bytes);
        var reader = new BinaryReader(stream);
        if (reader.ReadBytes(0).Length != 0 || stream.Position != 0) return 1;
        var array = reader.ReadBytes(bytes.Length + 23);
        if (array.Length != bytes.Length || array[0] != 255 || array[1048575] != 42
            || array[1048576] != 128 || array[1048580] != 201) return 2;
        bytes[1048580] = 2;
        if (array[1048580] != 201 || reader.ReadBytes(8).Length != 0) return 3;
        try { reader.ReadBytes(-1); return 4; } catch (ArgumentOutOfRangeException) {}
        try { reader.ReadUInt32(); return 5; } catch (EndOfStreamException) {}
        var dst = new MemoryStream();
        var writer = new BinaryWriter(dst);
        writer.Write(array, 1048575, 2);
        var result = dst.ToArray();
        return result.Length == 2 && result[0] == 42 && result[1] == 128 ? 0 : 6;
    }
    static int initialized;
    sealed class Pair {
        public Marker Tag { get; set; }
        public int Key;
        static Pair() { initialized++; }
        public Pair(int high, int low, Marker tag) {
            if (initialized != 1) throw new Exception("constructor before initializer");
            Key = high * 100 + low;
            Tag = tag;
        }
    }
    sealed class LazyPair {
        public static readonly Pair First = new Pair(4, 3, new Marker());
        public Pair Other;
        public LazyPair(Pair other) { Other = other; }
    }
    public static int ConstructorCalls() {
        object parent = new object();
        Marker v = new Marker { Count = 123, Parent = parent };
        for (int i = 0; i < 8; i++) {
            Pair p = new Pair(i, 7, v);
            if (p.Key != i * 100 + 7 || new LazyPair(p).Other != p) return 1;
            p.Tag = v;
            v.Count++;
            if (p.Tag.Count != 123 + i || p.Tag.Parent != parent) return 2;
        }
        return LazyPair.First.Key == 403 && initialized == 1 ? 0 : 3;
    }
    struct ColorInfo {
        public int Red, Green;
        public ColorInfo(int r, int g) { Red = r; Green = g; }
    }
    sealed class Swatch {
        public ColorInfo Tint;
        public int Code;
        public float Scale;
        public int Other;
        public Swatch() { Reset(); }
        public void Reset() {
            Tint = new ColorInfo(3, 7);
            Code = 9;
            Scale = 1.25f;
        }
    }
    public static int Snapshots() {
        Swatch first = new Swatch();
        for (int i = 0; i < 8; i++) {
            Swatch next = new Swatch();
            if (next.Code != 9 || next.Tint.Red != 3 || next.Tint.Green != 7 ||
                next.Scale != 1.25f || next.Other != 0) return 1;
            next.Tint.Green = i;
            next.Other = 42;
            next.Code++;
            if (next.Tint.Green != i || next.Other != 42 || next.Code != 10) return 2;
            next.Reset();
            if (next.Tint.Green != 7 || next.Other != 42 || next.Code != 9) return 5;
            if (first.Tint.Green != 7 || first.Other != 0 || first.Code != 9) return 3;
        }
        first.Tint.Red++;
        GC.Collect();
        return first.Tint.Red == 4 && new Swatch().Tint.Red == 3 ? 0 : 4;
    }
    static System.Collections.Generic.Dictionary<int,int> Make() {
        return new System.Collections.Generic.Dictionary<int,int>();
    }
    public static int EmptyTables() {
        for (int pass = 0; pass < 3; pass++) {
            var left = Make();
            var right = Make();
            if (left == right || left.Count != 0 || right.Count != 0) return 1;
            var leftKeys = left.Keys;
            var rightKeys = right.Keys;
            if (leftKeys == rightKeys || left.Values == right.Values) return 2;
            var cursor = right.GetEnumerator();
            left.Add(4, 7);
            if (cursor.MoveNext() || right.ContainsKey(4) || left[4] != 7) return 3;
            if (leftKeys.Count != 1 || rightKeys.Count != 0) return 4;
            GC.Collect();
            right.Add(4, 20);
            if (left[4] != 7 || right[4] != 20) return 5;
            left.Clear();
            if (rightKeys.Count != 1 || right[4] != 20) return 6;
            GC.Collect();
        }
        return 0;
    }
    class ParentItem { }
    sealed class ChildItem : ParentItem { }
    public static int VariantIteration() {
        var item = new ChildItem();
        var list = new List<ChildItem> { item };
        IEnumerable<ParentItem> view = list;
        if (view.First() != item) return 1;
        using (var cursor = view.GetEnumerator()) {
            if (!cursor.MoveNext() || cursor.Current != item) return 2;
            list.Add(item);
            try { cursor.MoveNext(); return 3; } catch (InvalidOperationException) {}
        }
        IEnumerable<ParentItem> readOnly = list.AsReadOnly();
        if (readOnly.First() != item) return 4;
        object ints = new List<int>();
        if (ints is IEnumerable<object> || (object)list is IList<ParentItem>) return 5;
        return 0;
    }
    public static Dictionary<int,int> IntegerTable() {
        var table = new Dictionary<int,int>(1024);
        table.Add(int.MinValue, int.MaxValue);
        table.Add(0, -1);
        return table;
    }
    [StructLayout(LayoutKind.Explicit)]
    struct Rgba {
        [FieldOffset(0)] public int Word;
        [FieldOffset(0)] public byte R;
        [FieldOffset(1)] public byte G;
        [FieldOffset(2)] public byte B;
        [FieldOffset(3)] public byte A;
    }
    struct Vertex { public float X; public Rgba Color; public int Tag; }
    public static int Overlay() {
        Vertex[] v = new Vertex[128];
        v[47].Color.Word = 0x21436507;
        v[47].Tag = 123;
        if (v[47].Color.B != 0x43 || v[47].Color.R != 7) return 1;
        v[47].Color.G = 0xfe;
        if (v[47].Color.Word != 0x2143fe07 || v[47].Tag != 123) return 2;
        Array.Copy(v, 47, v, 48, 1);
        v[47].Color.A = 0;
        GC.Collect();
        if (v[48].Color.Word != 0x2143fe07 || v[47].Color.Word != 0x43fe07) return 3;
        return v[46].Color.Word == 0 && v[46].Tag == 0 ? 0 : 4;
    }
    public static int FloatPairs() {
        var table = new Dictionary<int, float>(2);
        for (int i = -40; i < 40; ++i) table.Add(i, i * 0.25f);
        for (int i = -40; i < 0; ++i) table.Remove(i);
        for (int i = 40; i < 80; ++i) table.Add(i, i * 0.25f);
        table[0] = -0.0f;
        table[1] = float.PositiveInfinity;
        table[2] = float.NaN;
        GC.Collect();
        if (1.0f / table[0] != float.NegativeInfinity ||
            table[1] != float.PositiveInfinity || table[2] == table[2]) return 1;
        int count = 0;
        foreach (var pair in table) {
            if (pair.Key >= 3 && pair.Value != pair.Key * 0.25f) return 2;
            ++count;
        }
        if (count != 80) return 3;
        table.Remove(7);
        var snapshot = new Dictionary<int, float>(table);
        table.Clear();
        GC.Collect();
        if (snapshot.Count != 79 || snapshot.ContainsKey(7) || snapshot[79] != 19.75f) return 4;
        if (1.0f / snapshot[0] != float.NegativeInfinity ||
            snapshot[1] != float.PositiveInfinity || !float.IsNaN(snapshot[2])) return 5;
        return 0;
    }
    public static int IntegerPairs() {
        var table = new Dictionary<int,int>(1);
        for (int i = -21; i <= 21; i++) table.Add(i, ~i);
        for (int i = -21; i <= 21; i += 2) {
            if (!table.Remove(i)) return 1;
            table.Add(i, i * 2);
        }
        table[0] = int.MinValue;
        GC.Collect();
        int n = 0;
        foreach (var p in table) {
            int expected = p.Key == 0 ? int.MinValue : (p.Key & 1) != 0 ? p.Key * 2 : ~p.Key;
            if (p.Value != expected || table[p.Key] != expected) return 2;
            n++;
        }
        if (n != 43) return 3;
        table.Clear();
        table.Add(int.MinValue, int.MaxValue);
        if (table.Count != 1 || table[int.MinValue] != int.MaxValue) return 4;
        var refs = new Dictionary<int, object>();
        var item = new object();
        refs[1] = item;
        GC.Collect();
        return refs[1] == item ? 0 : 5;
    }
    struct Point { public int X, Y, Z; }
    static void Change(ref Point p) { p.Y = 71; }
    public static int RectangularAccess() {
        var data = new Point[2,3];
        data[1,2] = new Point { X = 15, Y = 42, Z = -9 };
        Change(ref data[1,2]);
        if (data[1,2].Y != 71 || data[1,1].Y != 0 || data.GetLength(1) != 3) return 1;
        var copy = (Point[,])data.Clone();
        Array.Clear(data, 5, 1);
        if (data[1,2].X != 0 || copy[1,2].X != 15 || copy[1,2].Z != -9) return 2;
        try { Change(ref data[2,0]); return 3; } catch (IndexOutOfRangeException) { }
        var a = new int[] { 1, 2, 3, 4, 5 };
        Array.Copy(a, 0, a, 1, 4);
        if (a[1] != 1 || a[4] != 4) return 4;
        return 0;
    }
    public static int BooleanStrings() {
        var no = Boolean.FalseString;
        var yes = Boolean.TrueString;
        if (no != "False" || yes != "True" || no == yes) return 1;
        GC.Collect();
        if (!Object.ReferenceEquals(no, Boolean.FalseString)
            || !Object.ReferenceEquals(yes, Boolean.TrueString)) return 2;
        if (Boolean.Parse(no) || !Boolean.Parse(yes) || String.Empty.Length != 0) return 3;
        return 0;
    }
    sealed class Properties {
        Marker Pair { get; set; }
        float Weight { get; set; }
        public bool Check(int n) {
            Pair = new Marker { Count = n, Parent = this };
            Weight = n + 0.25f;
            var copy = Pair;
            copy.Count++;
            GC.Collect();
            return Pair.Count == n && copy.Count == n + 1 &&
                   Object.ReferenceEquals(Pair.Parent, this) && Weight == n + 0.25f;
        }
    }
    public static int Accessors() {
        var a = new Properties();
        var b = new Properties();
        for (int i = 0; i < 8; i++) if (!a.Check(i) || !b.Check(-i)) return 1;
        return 0;
    }
    public static int CapacityAndCopy() {
        try { new Dictionary<int, float>(-1); return 1; }
        catch (ArgumentOutOfRangeException ex) {
            if (ex.ParamName != "capacity") return 2;
        }
        foreach (int capacity in new[] { 0, 1, 7 }) {
            var original = new Dictionary<int, float>(capacity);
            for (int k = -3; k < 7; k++) original.Add(k, k * 0.5f);
            var copy = new Dictionary<int, float>(original);
            copy[-3] = 8.5f;
            original.Remove(5);
            if (original[-3] != -1.5f || copy[-3] != 8.5f || copy[5] != 2.5f) return 3;
            if (original.Count != 9 || copy.Count != 10) return 4;
        }
        var nested = new Dictionary<int, Dictionary<int, int>>(1);
        nested[1] = new Dictionary<int, int>(1);
        nested[1][1] = 9;
        var shallow = new Dictionary<int, Dictionary<int, int>>(nested);
        shallow[1][1]++;
        return nested[1][1] == 10 ? 0 : 5;
    }
    public static int Main() {
        if (CapacityAndCopy() != 0) return 91;
        if (RectangularAccess() != 0) return 70;
        int n = Fields();
        if (n != 0) return n + 10;
        if (Accessors() != 0) return 90;
        if (BooleanStrings() != 0) return 80;
        n = ConstructorCalls();
        if (n != 0) return n + 20;
        n = Snapshots();
        if (n != 0) return n + 30;
        n = EmptyTables();
        if (n != 0) return n + 40;
        if (Overlay() != 0) return 58;
        if (FloatPairs() != 0) return 59;
        if (IntegerPairs() != 0) return 60;
        n = VariantIteration();
        return n == 0 ? Bytes() : n + 50;
    }
}

// Exposed to the Rust harness for explicit heap admission checks.
public sealed class AdmissionRecord {
    public int Value;
}
