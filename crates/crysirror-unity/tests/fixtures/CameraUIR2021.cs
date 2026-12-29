// SPDX-License-Identifier: MPL-2.0
// Compile together with CameraPass.cs. No player files required.
using System;
using System.Runtime.CompilerServices;

namespace UnityEngine {
    public struct Matrix4x4 {
        public float m00,m10,m20,m30,m01,m11,m21,m31,m02,m12,m22,m32,m03,m13,m23,m33;
    }
    public struct Vector3 { public float x,y,z; }
    public struct Bounds { public Vector3 m_Center, m_Extents; }
}
namespace UnityEngine.Rendering {
    public struct VertexAttributeDescriptor {
        public int attribute,format,dimension,stream;
    }
}
namespace UnityEngine.UIElements.UIR {
    using UnityEngine.Rendering;
    public static unsafe class Utility {
        [MethodImpl(MethodImplOptions.InternalCall)]
        static extern void RegisterIntermediateRenderer_Injected(Camera camera, Material material,
            ref Matrix4x4 transform,ref Bounds bounds,int layer,int shadow,bool receive,
            int priority,ulong scenes,int callbacks,IntPtr data,int bytes);
        [MethodImpl(MethodImplOptions.InternalCall)]
        static extern void NotifyOfUIREvents(bool on);
        [MethodImpl(MethodImplOptions.InternalCall)]
        static extern IntPtr GetVertexDeclaration(VertexAttributeDescriptor[] attributes);
        [MethodImpl(MethodImplOptions.InternalCall)]
        static extern void DrawRanges(IntPtr ib,IntPtr streams,int count,IntPtr ranges,int length,IntPtr declaration);
        static IntPtr declaration, indices, vertices, last;
        static int calls;
        public static int Calls() { return calls; }
        public static IntPtr Last() { return last; }
        public static void Setup(IntPtr ib,IntPtr vb) {
            indices=ib;
            vertices=vb;
            var a=new VertexAttributeDescriptor[7];
            for(int i=0;i<7;i++) {
                a[i].attribute=i==0?0:2+i;
                a[i].format=i==0||i==2?0:2;
                a[i].dimension=i==0?3:i==2?2:4;
            }
            declaration=GetVertexDeclaration(a);
            NotifyOfUIREvents(true);
        }
        static void Push(Camera camera,int value,int priority,int flags,float x) {
            int* p=stackalloc int[2];
            p[0]=value; p[1]=40;
            var m=new Matrix4x4();
            m.m00=m.m11=m.m22=m.m33=1;
            m.m03=x; m.m23=4;
            var b=new Bounds();
            b.m_Extents.x=b.m_Extents.y=b.m_Extents.z=1;
            RegisterIntermediateRenderer_Injected(camera,null,ref m,ref b,3,0,false,priority,1,flags,(IntPtr)p,8);
            p[0]=p[1]=-1;
        }
        static void RaiseRegisterIntermediateRenderers(Camera camera) {
            calls=0;
            Push(camera,2,10,2,0);
            Push(camera,1,1,7,0);
            Push(camera,9,0,7,1000);
        }
        static void RaiseRenderNodeAdd(IntPtr p) {
            int* data=(int*)p;
            data[1]++;
            calls=calls*10+data[0];
        }
        static void RaiseRenderNodeExecute(IntPtr p) {
            int* data=(int*)p;
            calls=calls*10+data[0];
            if(data[0]!=1) return;
            if(data[1]!=41) throw new Exception("payload not shared");
            last=p;
            IntPtr vb=vertices;
            int* r=stackalloc int[4];
            r[0]=0; r[1]=3; r[2]=0; r[3]=3;
            DrawRanges(indices,(IntPtr)(&vb),1,(IntPtr)r,1,declaration);
        }
        static void RaiseRenderNodeCleanup(IntPtr p) {
            calls=calls*10+*(int*)p;
        }
    }
}

