// SPDX-License-Identifier: MPL-2.0
// Human poses by transforms and by joint paths, and pixel data of volumes,
// arrays and cubemaps through native arrays.
using System;
using System.Collections.Generic;
using Unity.Collections;
using UnityEngine;

public static class Probe {
    static void Check(bool ok, string what) {
        if (!ok) throw new Exception(what);
    }
    static bool Near(float a, float b) { return Mathf.Abs(a - b) < 1e-3f; }

    static readonly string[] Bones = {
        "Hips", null, "Spine", "Hips", "Chest", "Spine", "Neck", "Chest", "Head", "Neck",
        "LeftUpperArm", "Chest", "LeftLowerArm", "LeftUpperArm", "LeftHand", "LeftLowerArm",
        "RightUpperArm", "Chest", "RightLowerArm", "RightUpperArm", "RightHand", "RightLowerArm",
        "LeftUpperLeg", "Hips", "LeftLowerLeg", "LeftUpperLeg", "LeftFoot", "LeftLowerLeg",
        "RightUpperLeg", "Hips", "RightLowerLeg", "RightUpperLeg", "RightFoot", "RightLowerLeg",
    };

    static void Poses() {
        var root = new GameObject("body").transform;
        var made = new Dictionary<string, Transform>();
        var paths = new List<string> { "" };
        var human = new List<HumanBone>();
        var skeleton = new List<SkeletonBone> { new SkeletonBone { name = "body", rotation = Quaternion.identity, scale = Vector3.one } };
        var at = new Dictionary<string, string>();
        for (int i = 0; i < Bones.Length; i += 2) {
            var bone = new GameObject(Bones[i]).transform;
            var parent = Bones[i + 1];
            bone.SetParent(parent == null ? root : made[parent], false);
            bone.localPosition = Vector3.up;
            made[Bones[i]] = bone;
            at[Bones[i]] = parent == null ? Bones[i] : at[parent] + "/" + Bones[i];
            paths.Add(at[Bones[i]]);
            human.Add(new HumanBone { boneName = Bones[i], humanName = Bones[i], limit = new HumanLimit { useDefaultValues = true } });
            skeleton.Add(new SkeletonBone { name = Bones[i], position = Vector3.up, rotation = Quaternion.identity, scale = Vector3.one });
        }
        var avatar = AvatarBuilder.BuildHumanAvatar(root.gameObject, new HumanDescription { human = human.ToArray(), skeleton = skeleton.ToArray() });
        Check(avatar.isValid && avatar.isHuman, "avatar");
        var pose = new HumanPose();
        using (var handler = new HumanPoseHandler(avatar, root)) {
            handler.GetHumanPose(ref pose);
            Check(pose.muscles.Length == HumanTrait.MuscleCount && Near(pose.bodyPosition.y, 1), "bound pose " + pose.bodyPosition);
            pose.muscles[0] = 0.5f;
            handler.SetHumanPose(ref pose);
            var again = new HumanPose();
            handler.GetHumanPose(ref again);
            Check(Near(again.muscles[0], 0.5f), "bound muscle " + again.muscles[0]);
        }
        using (var handler = new HumanPoseHandler(avatar, paths.ToArray())) {
            pose.bodyPosition = new Vector3(0, 2, 3);
            pose.bodyRotation = Quaternion.identity;
            handler.SetInternalHumanPose(ref pose);
            var joints = new NativeArray<float>(paths.Count * 7, Allocator.Temp);
            handler.GetInternalAvatarPose(joints);
            Check(Near(joints[7 + 1], 2) && Near(joints[7 + 2], 3) && Near(joints[7 + 6], 1), "hips joint");
            // Moving the root moves the body with it.
            joints[0] = 5;
            handler.SetInternalAvatarPose(joints);
            var read = new HumanPose();
            handler.GetInternalHumanPose(ref read);
            Check(Near(read.bodyPosition.x, 5) && Near(read.muscles[0], 0.5f), "internal pose " + read.bodyPosition + read.muscles[0]);
            joints.Dispose();
        }
    }

    static void Put<T>(NativeArray<T> data, int index, T value) where T : struct { data[index] = value; }

    static void Pixels() {
        var volume = new Texture3D(2, 2, 2, TextureFormat.RGBA32, true);
        var voxels = volume.GetPixelData<Color32>(0);
        Check(voxels.Length == 8, "voxel count");
        for (int i = 0; i < 8; i++) voxels[i] = new Color32((byte)i, 0, 0, 255);
        Check(volume.GetPixels32(0)[5].r == 5, "voxels read");
        volume.SetPixels32(new Color32[8]);
        Check(voxels[5].r == 0, "voxels written");
        voxels[5] = new Color32(9, 0, 0, 255);
        volume.Apply(false);
        Check(volume.GetPixels32(0)[5].r == 9, "voxels applied");

        var array = new Texture2DArray(2, 2, 3, TextureFormat.R8, true);
        Put<byte>(array.GetPixelData<byte>(0, 2), 3, 7);
        Put<byte>(array.GetPixelData<byte>(1, 1), 0, 8);
        Check(array.GetPixels32(2, 0)[3].r == 7 && array.GetPixels32(1, 1)[0].r == 8 && array.GetPixels32(1, 0)[3].r == 0, "array slices");

        var cube = new Cubemap(2, TextureFormat.RGBA32, true);
        Put(cube.GetPixelData<Color32>(0, CubemapFace.NegativeY), 1, new Color32(255, 0, 0, 255));
        Check(cube.GetPixels(CubemapFace.NegativeY)[1].r == 1 && cube.GetPixels(CubemapFace.PositiveY)[1].r == 0, "cube faces");

        var cubes = new CubemapArray(2, 2, TextureFormat.RGBA32, true);
        Put(cubes.GetPixelData<Color32>(0, CubemapFace.PositiveZ, 1), 2, new Color32(0, 255, 0, 255));
        Check(cubes.GetPixels32(CubemapFace.PositiveZ, 1)[2].g == 255, "cube array faces");
    }

    public static int Run() {
        Poses();
        Pixels();
        return 1;
    }
}
