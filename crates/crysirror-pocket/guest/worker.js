// SPDX-License-Identifier: MPL-2.0
__pocketWorker.declareChannel(1, 1, 16, 1, 1);
__pocketWorker.declareChannel(2, 1, 16, 1, 0);
globalThis.__pocketWorkerTurn = (ctx, facts) => {
    if (typeof ui !== "undefined") throw Error("unexpected UI access");
    for (const fact of facts)
        if (fact.kind === 7) __pocketWorker.publish(2, new Uint8Array([fact.data[0] + 1]));
};
