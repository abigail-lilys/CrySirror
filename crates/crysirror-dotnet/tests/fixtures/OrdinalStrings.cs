// SPDX-License-Identifier: MPL-2.0
using System;

public static class OrdinalStrings
{
    public static int Whole()
    {
        if (String.CompareOrdinal(null, null) != 0 || String.CompareOrdinal(null, "") != -1) return 1;
        if (String.CompareOrdinal("", "z") != -122) return 2;
        if (String.CompareOrdinal("a", "azzz") != -122) return 3;
        if (String.CompareOrdinal("ab", "abzzz") != -3) return 4;
        if (String.CompareOrdinal("abc", "abc\0zz") != -3) return 5;
        if (String.CompareOrdinal("x\uD800", "x\uDC00") != -1024) return 6;
        return 0;
    }

    public static int Slice()
    {
        if (String.CompareOrdinal(null, -1, "b", 10, -1) != -1) return 1;
        if (String.CompareOrdinal(null, -1, null, -1, -1) != 0) return 2;
        if (String.CompareOrdinal("abc", 1, "bcz", 0, int.MaxValue) != -1) return 3;
        if (String.CompareOrdinal("abc", 1, "bcz", 0, 2) != 0) return 4;
        if (String.CompareOrdinal("a", 0, "azzz", 0, 4) != -3) return 5;
        if (String.CompareOrdinal("a", 1, "zzz", 0, 40) != -3) return 6;
        if (String.CompareOrdinal("a\uD800X", 1, "b\uDC00Y", 1, 1) != -1024) return 7;
        if (String.CompareOrdinal("abc", 0, "abc", 1, 0) != 0) return 8;
        if (String.CompareOrdinal("ab", 1, "a", 0, 1) != 1) return 9;
        if (String.CompareOrdinal("az", 1, "az", 0, 1) != 25) return 10;
        return 0;
    }

    public static int Comparison()
    {
        const StringComparison mode = StringComparison.Ordinal;
        if (String.Compare("a", "azzz", mode) != -122) return 1;
        if (String.Compare("a", 0, "azzz", 0, 4, mode) != -3) return 2;
        if (String.Compare("x\0a", 1, "y\0z", 1, 2, mode) != -25) return 3;
        if (String.Compare(null, -1, "z", -1, -1, mode) != -1) return 4;
        try { String.Compare("x", 9, "x", -1, 0, mode); return 5; }
        catch (ArgumentOutOfRangeException e) { if (e.ParamName != "indexB") return 6; }
        try { String.Compare("x", 1, "x", 1, -1, mode); return 7; }
        catch (ArgumentOutOfRangeException e) { if (e.ParamName != "length") return 8; }
        return 0;
    }

    public static int Chars()
    {
        string s = "A\uD800\0\uDC00";
        char[] part = s.ToCharArray(1, 3);
        if (part.Length != 3 || part[0] != '\uD800' || part[1] != 0 || part[2] != '\uDC00') return 1;
        part[1] = 'Z';
        if (s[2] != 0 || s.ToCharArray()[2] != 0 || s.ToCharArray(4, 0).Length != 0) return 2;
        try { s.ToCharArray(3, 2); return 3; }
        catch (ArgumentOutOfRangeException e) { if (e.ParamName != "startIndex") return 4; }
        try { s.ToCharArray(0, -1); return 5; }
        catch (ArgumentOutOfRangeException e) { if (e.ParamName != "length") return 6; }
        try { s.ToCharArray(0, int.MinValue); return 7; }
        catch (ArgumentOutOfRangeException e) { if (e.ParamName != "startIndex") return 8; }
        return 0;
    }

    public static int Copy()
    {
        string s = "ab\0\uDFFF";
        string t = String.Copy(s);
        if (Object.ReferenceEquals(s, t) || t != s) return 1;
        if (Object.ReferenceEquals("", String.Copy(""))) return 2;
        try { String.Copy(null); return 3; }
        catch (ArgumentNullException e) { if (e.ParamName != "str") return 4; }
        return 0;
    }

    public static int Clone()
    {
        string s = "x\uDFFF";
        return Object.ReferenceEquals(s, s.Clone()) ? 0 : 1;
    }

    public static int Profile()
    {
        try { String.CompareOrdinal("a", -1, "b", -1, -1); return 1; }
        catch (ArgumentOutOfRangeException e)
        {
            if (e.ParamName != "count" && e.ParamName != "length") return 2;
            bool old = e.ParamName == "count";
            try { String.CompareOrdinal("a", 3, "b", -2, 0); return 3; }
            catch (ArgumentOutOfRangeException bad)
            {
                if (bad.ParamName != (old ? "indexA" : "indexB")) return 4;
            }
            try { String.CompareOrdinal("a", 1, "b", 2, 0); return 5; }
            catch (ArgumentOutOfRangeException bad)
            {
                if (bad.ParamName != "indexB") return 6;
            }
            return old ? 100 : 0;
        }
    }

    public static void Main()
    {
        Console.WriteLine(Whole());
        Console.WriteLine(Slice());
        Console.WriteLine(Comparison());
        Console.WriteLine(Chars());
        Console.WriteLine(Copy());
        Console.WriteLine(Clone());
        Console.WriteLine(Profile());
    }
}
