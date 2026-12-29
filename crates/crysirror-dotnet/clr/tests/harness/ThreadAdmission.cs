// SPDX-License-Identifier: MPL-2.0
using System.Threading;

public static class ThreadAdmission {
    static int completed;
    static Thread pending;
    static void Finish() { ++completed; }

    public static int Retain(int count) {
        completed = 0;
        var rows = new Thread[count];
        for (int i = 0; i < count; i++) {
            rows[i] = new Thread(Finish);
            rows[i].Start();
            rows[i].Join();
        }
        foreach (Thread t in rows)
            if (t.IsAlive || (t.ThreadState & ThreadState.Stopped) == 0) return -1;
        return completed;
    }

    public static void Prepare() { pending = new Thread(Finish); }
    public static int Start() {
        pending.Start();
        pending.Join();
        return completed;
    }
}
