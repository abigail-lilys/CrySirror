// SPDX-License-Identifier: MPL-2.0
using System;

// Compile as an optimized net8.0 executable. Main prints one fingerprint per
// operation for the exact same DLL that the two interpreter profiles load.
public static class FloatScalar
{
    static int Single(int op, float x, float y)
    {
        switch (op)
        {
            case 0: return (float.IsInteger(x) ? 1 : 0) | (float.IsOddInteger(x) ? 2 : 0)
                | (float.IsEvenInteger(x) ? 4 : 0) | (float.IsPow2(x) ? 8 : 0)
                | (float.IsRealNumber(x) ? 16 : 0);
            case 1: try { return float.Sign(x); } catch (ArithmeticException) { return -99; }
            case 2: return float.ILogB(x);
            case 3: return BitConverter.SingleToInt32Bits(float.BitIncrement(x));
            case 4: return BitConverter.SingleToInt32Bits(float.BitDecrement(x));
            case 5: return BitConverter.SingleToInt32Bits(float.ScaleB(x, -2));
            case 6: return BitConverter.SingleToInt32Bits(float.DegreesToRadians(x));
            case 7: return BitConverter.SingleToInt32Bits(float.RadiansToDegrees(x));
            case 8: return BitConverter.SingleToInt32Bits(float.Abs(x));
            case 9: return BitConverter.SingleToInt32Bits(float.Min(x, y));
            case 10: return BitConverter.SingleToInt32Bits(float.Max(x, y));
            case 11: return BitConverter.SingleToInt32Bits(float.MinNumber(x, y));
            case 12: return BitConverter.SingleToInt32Bits(float.MaxNumber(x, y));
            case 13: return BitConverter.SingleToInt32Bits(float.MinMagnitude(x, y));
            case 14: return BitConverter.SingleToInt32Bits(float.MaxMagnitude(x, y));
            case 15: return BitConverter.SingleToInt32Bits(float.MinMagnitudeNumber(x, y));
            case 16: return BitConverter.SingleToInt32Bits(float.MaxMagnitudeNumber(x, y));
            case 17: return BitConverter.SingleToInt32Bits(float.CopySign(x, y));
            case 18: try { return BitConverter.SingleToInt32Bits(float.Clamp(-0f, x, y)); }
                catch (ArgumentException e) { return e.ParamName == null ? -101 : -102; }
            case 19: return BitConverter.SingleToInt32Bits(float.Ieee754Remainder(x, y));
            case 20: return BitConverter.SingleToInt32Bits(float.Lerp(x, y, 1.25f));
            default: return BitConverter.SingleToInt32Bits(float.FusedMultiplyAdd(x, y, -1f));
        }
    }

    static long Double(int op, double x, double y)
    {
        switch (op)
        {
            case 0: return (double.IsInteger(x) ? 1 : 0) | (double.IsOddInteger(x) ? 2 : 0)
                | (double.IsEvenInteger(x) ? 4 : 0) | (double.IsPow2(x) ? 8 : 0)
                | (double.IsRealNumber(x) ? 16 : 0);
            case 1: try { return double.Sign(x); } catch (ArithmeticException) { return -99; }
            case 2: return double.ILogB(x);
            case 3: return BitConverter.DoubleToInt64Bits(double.BitIncrement(x));
            case 4: return BitConverter.DoubleToInt64Bits(double.BitDecrement(x));
            case 5: return BitConverter.DoubleToInt64Bits(double.ScaleB(x, -2));
            case 6: return BitConverter.DoubleToInt64Bits(double.DegreesToRadians(x));
            case 7: return BitConverter.DoubleToInt64Bits(double.RadiansToDegrees(x));
            case 8: return BitConverter.DoubleToInt64Bits(double.Abs(x));
            case 9: return BitConverter.DoubleToInt64Bits(double.Min(x, y));
            case 10: return BitConverter.DoubleToInt64Bits(double.Max(x, y));
            case 11: return BitConverter.DoubleToInt64Bits(double.MinNumber(x, y));
            case 12: return BitConverter.DoubleToInt64Bits(double.MaxNumber(x, y));
            case 13: return BitConverter.DoubleToInt64Bits(double.MinMagnitude(x, y));
            case 14: return BitConverter.DoubleToInt64Bits(double.MaxMagnitude(x, y));
            case 15: return BitConverter.DoubleToInt64Bits(double.MinMagnitudeNumber(x, y));
            case 16: return BitConverter.DoubleToInt64Bits(double.MaxMagnitudeNumber(x, y));
            case 17: return BitConverter.DoubleToInt64Bits(double.CopySign(x, y));
            case 18: try { return BitConverter.DoubleToInt64Bits(double.Clamp(-0d, x, y)); }
                catch (ArgumentException e) { return e.ParamName == null ? -101 : -102; }
            case 19: return BitConverter.DoubleToInt64Bits(double.Ieee754Remainder(x, y));
            case 20: return BitConverter.DoubleToInt64Bits(double.Lerp(x, y, 1.25d));
            default: return BitConverter.DoubleToInt64Bits(double.FusedMultiplyAdd(x, y, -1d));
        }
    }

    public static long Check(int op)
    {
        var f = new float[] {
            0f, -0f, 1, -1, 2, -3, 0.5f, -1.25f, 34913, 16777215, 16777216, float.MaxValue,
            float.Epsilon, 2 * float.Epsilon, 3 * float.Epsilon, -float.Epsilon,
            BitConverter.Int32BitsToSingle(0x00800000),
            float.PositiveInfinity, float.NegativeInfinity,
            BitConverter.Int32BitsToSingle(0x7fc01234),
            BitConverter.Int32BitsToSingle(unchecked((int)0xffc05678)) };
        var d = new double[] {
            0d, -0d, 1, -1, 2, -3, 0.5, -1.25, 34913, 9007199254740991, 9007199254740992, double.MaxValue,
            double.Epsilon, 2 * double.Epsilon, 3 * double.Epsilon, -double.Epsilon,
            BitConverter.Int64BitsToDouble(0x0010000000000000),
            double.PositiveInfinity, double.NegativeInfinity,
            BitConverter.Int64BitsToDouble(0x7ff8000000001234),
            BitConverter.Int64BitsToDouble(unchecked((long)0xfff8000000005678)) };
        long h = 13;
        // Don't compare hardware-dependent NaN propagation in arithmetic.
        int n = op >= 20 ? 17 : f.Length;
        for (int i = 0; i < n; i++)
            for (int j = 0; j < (op < 9 ? 1 : n); j++)
            {
                h = unchecked(h * 16777619 + Single(op, f[i], f[j]));
                h = unchecked(h * 16777619 + Double(op, d[i], d[j]));
            }
        return h;
    }

    public static void Main()
    {
        for (int i = 0; i <= 21; i++) Console.WriteLine(Check(i));
    }
}
