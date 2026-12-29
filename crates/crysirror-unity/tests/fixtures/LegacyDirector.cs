// SPDX-License-Identifier: MPL-2.0
using UnityEngine.Experimental.Director;

public sealed class LegacyActor :
#if REFERENCE
    Playable
#else
    CustomAnimationPlayable
#endif
{
    static int lastState;
    static float seek;
    static float prepared;
    static int frames;

    public override void OnSetTime(float t) { seek = t; }
    public override void OnSetPlayState(PlayState state) { lastState = (int)state; }
    public override void PrepareFrame(FrameData data) {
        prepared = data.time;
        frames++;
    }

    public static int StartNode(DirectorPlayer player) {
#if REFERENCE
        Playable p = new LegacyActor();
#else
        Playable p = Playable.Create<LegacyActor>();
#endif
        p.time = 2.5;
        p.state = PlayState.Playing;
        player.Play(p);
        return (int)(seek * 100) + lastState;
    }

    public static int Result() { return 1000 * frames + (int)(prepared * 100); }
}
