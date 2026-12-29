// SPDX-License-Identifier: MPL-2.0
using System;
using System.Threading;
using System.Threading.Tasks;
using UnityEngine;

public static class Probe {
    static int finished;
    static Exception failure;
    static int thread;

    static void Check(bool ok, string what) {
        if (!ok) throw new Exception(what);
        if (Thread.CurrentThread.ManagedThreadId != thread) throw new Exception(what + ": wrong thread");
    }

    static async void Track(Func<Task> body) {
        try {
            await body();
            finished++;
        } catch (Exception e) {
            failure = e;
        }
    }

    static async Task Delays() {
        var frame = Time.frameCount;
        await Task.Yield();
        Check(Time.frameCount > frame, "yield resumes in a later frame");
        await Task.Delay(5);
        Check(true, "delay");
        var value = await Task.Run(() => 6 * 7);
        Check(value == 42, "worker result");
        // Unity objects are usable again after the worker.
        var go = new GameObject("after");
        Check(go.name == "after", "main thread object");
    }

    static async Task Posts() {
        int posted = 0;
        var context = SynchronizationContext.Current;
        Check(context != null && context.GetType().Name == "UnitySynchronizationContext", "context");
        context.Post(_ => posted++, null);
        Check(posted == 0, "post is deferred");
        await Task.Yield();
        await Task.Yield();
        Check(posted == 1, "post ran");
    }

#if R2023_1
    static async Task Awaitables() {
        var frame = Time.frameCount;
        await Awaitable.NextFrameAsync();
        Check(Time.frameCount == frame + 1, "next frame");
        var time = Time.time;
        await Awaitable.WaitForSecondsAsync(0.1f);
        Check(Time.time >= time + 0.1f, "seconds");
        await Awaitable.EndOfFrameAsync();
        await Awaitable.FixedUpdateAsync();
        Check(Time.inFixedTimeStep, "fixed update");
        var source = new CancellationTokenSource();
        var wait = Awaitable.WaitForSecondsAsync(1000f, source.Token);
        source.Cancel();
        bool canceled = false;
        try { await wait; } catch (OperationCanceledException) { canceled = true; }
        Check(canceled, "cancelled wait");
        await Awaitable.BackgroundThreadAsync();
        await Awaitable.MainThreadAsync();
        Check(await Sum() == 3, "awaitable result");
    }

    static async Awaitable<int> Sum() {
        await Awaitable.NextFrameAsync();
        return 3;
    }
#endif

    static int expected;

    public static int Run() {
        thread = Thread.CurrentThread.ManagedThreadId;
        Track(Delays);
        Track(Posts);
        expected = 2;
#if R2023_1
        Track(Awaitables);
        expected++;
#endif
        return 1;
    }

    public static int Done() {
        if (failure != null) throw new Exception("async: " + failure, failure);
        return finished == expected ? 1 : 0;
    }
}
