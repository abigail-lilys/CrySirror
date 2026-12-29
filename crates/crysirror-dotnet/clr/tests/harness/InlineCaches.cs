using System; using System.Collections.Generic; using System.Runtime.CompilerServices; using System.Runtime.InteropServices;
interface IShape { int Area(int k); int Tag { get; } }
abstract class Shape : IShape { public int id; public abstract int Area(int k); public virtual int Tag { get { return id; } } public override string ToString() { return "S" + id; } }
class A : Shape { public override int Area(int k) { return k + id; } }
class B : Shape { public override int Area(int k) { return k * 2 + id; } public override int Tag { get { return -id; } } }
class C : B { public override int Area(int k) { return base.Area(k) + 1; } }
class D : Shape { public override int Area(int k) { if (k % 5 == 0) throw new InvalidOperationException("d" + k); return k; } }
class E5 : A { public new int id; public int Both() { return id * 100 + base.id; } }
class F : IShape { int IShape.Area(int k) { return 7; } public int Tag { get { return 9; } } }
struct V { public float x, y; public int n; public V(float a, float b) { x = a; y = b; n = 0; } public void Bump(double d) { x += (float)d; y = (float)(y * 1.1); n++; } public float Sum() { return x + y; } public static V operator +(V a, V b) { return new V(a.x + b.x, a.y + b.y); } }
[StructLayout(LayoutKind.Explicit)] struct U { [FieldOffset(0)] public int i; [FieldOffset(0)] public float f; public void SetF(float v) { f = v; } }
class Fl { public float f; public double d; public byte b; public short s; public V v; public Fl next; public float P { get; set; } public double Q { get; set; } public object O { get; set; } }
class G<T> { public static int count; public T value; public T Get() { count++; return value; } public T Prop { get { return value; } set { this.value = value; } } }
class Lazy1 { public static int z = Log.Hit(1); public static int Get() { return z; } }
class Bad { static Bad() {} public static int q = Log.Throw(); }
static class Log { public static int hits; public static int Hit(int n) { hits += n; return hits * 10; } public static int Throw() { throw new ArgumentException("bad cctor"); } }
class Tls { [ThreadStatic] public static int t; public static float sf; public static double sd; public static byte sb; }
class NoCtor { public int a = 5; public string s = "q"; public NoCtor() {} public NoCtor(int z) : this() { a += z; } }
enum By : byte { X = 200, Y = 3 }
public class InlineCaches {
  static long h = 17; static void Mix(long v) { h = unchecked(h * 31 + v); }
  static float sf; static void Mix(float v) { sf = v; Mix((double)sf); } static void Mix(double v) { Mix(BitConverter.DoubleToInt64Bits(v)); } static void Mix(string s) { foreach (char c in s) Mix((long)c); }
  static int Rec(int n) { return n <= 0 ? 0 : 1 + Rec(n - 1); }
  static int Div(int a, int b) { return a / b; }
  static int Guard(int a, int b) { try { return Div(a, b); } catch (DivideByZeroException) { return -1; } finally { h++; } }
  static T Id<T>(T v) { return v; }
  static string Kind<T>(object o) { return (o is T) ? "y" : "n"; }
  static void Out(string n) { Console.WriteLine(n + " " + h); h = 17; }
  static int Refs(ref int a, out int b) { b = a++; return a; }
  static void RefV(ref V v) { v.x += 1; v.Bump(.3); }
  public static void Main() {
    Shape[] shapes = { new A { id = 1 }, new B { id = 2 }, new C { id = 3 }, new D { id = 4 }, new E5 { id = 5 } };
    IShape[] all = { shapes[0], shapes[1], new F(), shapes[2], shapes[3], shapes[4] };
    for (int i = 0; i < 60; i++) { foreach (var s in all) { try { Mix(s.Area(i)); } catch (InvalidOperationException e) { Mix(e.Message); } Mix(s.Tag); } }
    Out("virtual");
    for (int i = 0; i < 40; i++) { Shape s = i % 7 == 3 ? null : shapes[i % 5]; try { Mix(s.Area(i)); } catch (NullReferenceException) { Mix(1000 + i); } catch (Exception e) { Mix(e.Message); } try { Mix(s.id); } catch (NullReferenceException) { Mix(5); } Mix(string.Concat(s)); }
    Mix(((E5)shapes[4]).Both()); shapes[4].id = 77; ((E5)shapes[4]).id = 78; Mix(((E5)shapes[4]).Both()); Out("null");
    for (int i = 0; i < 10; i++) { Mix(Guard(i, i % 3)); try { try { Div(1, 0); } finally { Mix(3); } } catch (Exception e) { Mix(e.GetType().Name); } } Mix(Rec(300)); Out("except");
    var v = new V(1, 2); var d = new V(.1f, .2f); for (int i = 0; i < 50; i++) { v = v + d; v.Bump(.01); RefV(ref v); var c = v; c.Bump(5); Mix(v.Sum()); Mix(c.x); Mix(v.n); }
    var box = (object)v; var un = (V)box; un.Bump(1); Mix(((V)box).x); Mix(un.x); var vs = new V[3]; for (int i = 0; i < 9; i++) { vs[i % 3].Bump(i); vs[i % 3].x += .7f; Mix(vs[i % 3].Sum()); } Out("struct");
    U u = new U(); for (int i = 0; i < 9; i++) { u.f = i * 1.5f; Mix(u.i); u.SetF(i * 2.5f); Mix(u.i); u.i = 0x40490fdb + i; Mix(u.f); } Out("union");
    var fl = new Fl(); for (int i = 0; i < 40; i++) { fl.f = (float)(i * 1.0 / 3); fl.d = fl.f * 1.1; fl.d = fl.f; fl.f += .1f; fl.b = (byte)(i * 50); fl.b++; fl.s = (short)(i * 5000); fl.P = i / 7f; fl.P *= 1.01f; fl.Q = fl.P; fl.O = i % 2 == 0 ? (object)fl : null; fl.v.x += .3f; fl.v.Bump(fl.d); fl.next = i % 3 == 0 ? new Fl { f = i } : fl.next; Mix(fl.f); Mix(fl.d); Mix(fl.b); Mix(fl.s); Mix(fl.P); Mix(fl.Q); Mix(fl.O == null ? 0 : 1); Mix(fl.v.x); Mix(fl.next.f); } Out("fields");
    var gi = new G<int> { value = 4 }; var gs = new G<string> { value = "abc" }; var gd = new G<double> { value = 1.25 };
    for (int i = 0; i < 20; i++) { Mix(gi.Get()); Mix(gs.Get()); Mix(gd.Get()); gi.Prop += i; gs.Prop += "z"; gd.Prop *= 1.5; Mix(Id(i)); Mix(Id("k")); Mix(Id(.5)); } Mix(G<int>.count); Mix(G<string>.count * 3); Mix(Kind<int>(3) + Kind<string>(3) + Kind<string>("a") + Kind<Shape>(shapes[1]) + Kind<IShape>(shapes[1]) + Kind<A>(shapes[1])); Out("generic");
    for (int i = 0; i < 3; i++) { Mix(Lazy1.Get()); Mix(Lazy1.z); Lazy1.z++; } Mix(Log.hits); for (int i = 0; i < 3; i++) { try { Mix(Bad.q); } catch (TypeInitializationException e) { Mix(e.InnerException.Message); } } Out("statics");
    for (int i = 0; i < 300; i++) { Tls.t += i; Tls.sf = (float)(Tls.sf + .1); Tls.sd = Tls.sf; Tls.sb += 7; } Mix(Tls.t); Mix(Tls.sf); Mix(Tls.sd); Mix(Tls.sb); var th = new System.Threading.Thread(() => { for (int i = 0; i < 9; i++) Tls.t++; Mix(Tls.t); }); th.Start(); th.Join(); Mix(Tls.t); Out("tls");
    object[] objs = { "s", 3, shapes[0], shapes[2], null, new int[2], new Shape[1], 2.5, By.X, new List<int>() };
    for (int r = 0; r < 4; r++) foreach (var o in objs) { Mix(o is Shape ? 1 : 0); Mix(o is B ? 1 : 0); Mix(o is IShape ? 1 : 0); Mix(o as string ?? "-"); Mix(o is Array ? 1 : 0); Mix(o is int? ? 1 : 0); try { var b = (B)o; Mix(b == null ? 2 : b.id); } catch (InvalidCastException) { Mix(9); } try { Mix((int)o); } catch (InvalidCastException) { Mix(8); } catch (NullReferenceException) { Mix(7); } } Out("casts");
    var ba = new byte[4]; var sa = new short[4]; var ua = new uint[4]; var la = new long[4]; var fa = new float[4]; var da = new double[4]; var ca = new char[4]; var sba = new sbyte[4]; var boa = new bool[4]; var ea = new By[4]; var usa = new ushort[4]; var ula = new ulong[4];
    for (int i = 0; i < 40; i++) { int j = i & 3; ba[j] += 77; sa[j] += 9999; ua[j] += 0x7fffffff; la[j] += long.MaxValue / 7; fa[j] = (float)(fa[j] + .1); da[j] = fa[j] * 1.1; ca[j] += 'z'; sba[j] -= 77; boa[j] = !boa[j]; ea[j] = (i & 1) == 0 ? By.X : By.Y; usa[j] += 30000; ula[j] -= 3; Mix(ba[j]); Mix(sa[j]); Mix(ua[j]); Mix(la[j]); Mix(fa[j]); Mix(da[j]); Mix(ca[j]); Mix(sba[j]); Mix(boa[j] ? 1 : 0); Mix((int)ea[j]); Mix(usa[j]); Mix((long)ula[j]); try { Mix(ba[i % 6]); } catch (IndexOutOfRangeException) { Mix(6); } try { sa[i % 9 - 2] = 1; } catch (IndexOutOfRangeException) { Mix(4); } }
    object[] co = new string[2]; try { co[0] = "ok"; co[1] = new object(); } catch (ArrayTypeMismatchException) { Mix(44); } var sh = new Shape[3]; sh[0] = shapes[1]; sh[1] = shapes[2]; Mix(sh[0].Area(3) + sh[1].Area(4)); var md = new int[3, 4]; for (int i = 0; i < 12; i++) md[i / 4, i % 4] = i * i; Mix(md[2, 3]); int[] na = null; try { Mix(na.Length); } catch (NullReferenceException) { Mix(12); } try { Mix(na[0]); } catch (NullReferenceException) { Mix(13); } var g3 = new G<int>[2]; g3[1] = gi; Mix(g3[1].value); Out("arrays");
    var li = new List<int>(); var ls = new List<string>(); IList<int> il = li; for (int i = 0; i < 30; i++) { li.Add(i * 3); ls.Add("s" + i); Mix(li[i / 2]); Mix(ls[i]); Mix(li.Count); Mix(il[i]); li[i / 3] ^= 5; try { Mix(li[i + 1]); } catch (ArgumentOutOfRangeException) { Mix(55); } try { Mix(li[-1]); } catch (ArgumentOutOfRangeException) { Mix(56); } } foreach (var q in li) Mix(q); try { foreach (var q in li) li[0] = 1; } catch (InvalidOperationException) { Mix(57); } List<int> nl = null; try { Mix(nl.Count); } catch (NullReferenceException) { Mix(58); } Out("list");
    int k = 3; Func<int, int> f1 = x => x + k; Func<int, int> f2 = Rec; Action act = () => k++; act += () => k *= 2; Func<string, int> bound = "abcab".LastIndexOf; Func<int, int> f3 = shapes[1].Area; Func<int, int> bad = x => Div(5, x); Func<int, int> nf = null;
    for (int i = 0; i < 20; i++) { Mix(f1(i)); Mix(f2(i)); if (i < 8) act(); Mix(k); Mix(bound("a")); Mix(f3(i)); try { Mix(bad(i % 4)); } catch (DivideByZeroException) { Mix(61); } try { nf(1); } catch (NullReferenceException) { Mix(62); } Mix((i % 2 == 0 ? f1 : f2)(i)); } Out("delegates");
    for (int i = 0; i < 20; i++) { var n = new NoCtor(); var m = new NoCtor(i); Mix(n.a + m.a); Mix(m.s); var o = new object(); Mix(o.Equals(o) ? 1 : 0); int w = i, z; Mix(Refs(ref w, out z) + z); try { new D().Area(5 * i); } catch (InvalidOperationException e) { Mix(e.Message); } } Out("new");
    uint um = 0x80000000; int im = int.MinValue; long lm = -5; double nan = double.NaN; for (int i = 1; i < 9; i++) { Mix(um > (uint)i ? 1 : 0); Mix(im < i ? 1 : 0); Mix(um / (uint)i); Mix(im / i); Mix(lm >> i); Mix(nan < i ? 1 : 0); Mix(!(nan >= i) ? 1 : 0); Mix(1f / i * 3f); Mix((int)(i * -1.7)); Mix(unchecked(im * i - i)); Mix(im ^ i | 3 & i); try { Mix(checked(int.MaxValue - 4 + i)); } catch (OverflowException) { Mix(71); } } Out("numeric");
  }
}
