// SPDX-License-Identifier: MPL-2.0
ui.svcOpen("pocket.overlay");
const view = ui.createNode(0);
ui.insertBefore(1, view, 0);
ui.setProp(view, 1, 12);
ui.setProp(view, 2, 8);
const channels = globalThis.__pocketWorkerChannels;
if (channels) {
    channels.configure(1, 1);
    channels.configure(2, 1);
}
globalThis.frame = (buttons, a, b, c, d, e, f, g, h, pointer) => {
    if (pointer && pointer.buttons) {
        ui.svcSend(ui.svcPoll().trim() + buttons + ":" + pointer.x);
        ui.setProp(view, 64, 0xff0000ff);
        if (channels) channels.publish(1, new Uint8Array([buttons]));
    } else {
        ui.setProp(view, 64, 0xff00ff00);
        if (channels) ui.svcSend("worker=" + channels.observe(2)[0][0]);
    }
};
