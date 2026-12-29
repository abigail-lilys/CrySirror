// SPDX-License-Identifier: MPL-2.0
// GXM single-layer profile. Resolve the depth comparison in the fragment
// stage. The shadow texture and the normal buffer are 2D on this tier.
fn sun_shadow(world:vec3<f32>, nl:f32, pixel:vec2<f32>)->f32 {
    let m=mat4x4<f32>(frame.cascades[0],frame.cascades[1],frame.cascades[2],frame.cascades[3]);
    let p=m*vec4<f32>(world,1.);
    let q=p.xyz/p.w;
    let uv=q.xy*vec2<f32>(0.5,-0.5)+0.5;
    if any(uv<vec2<f32>(0.)) || any(uv>vec2<f32>(1.)) || q.z>1. {return 1.;}
    let size=vec2<i32>(textureDimensions(shadow_map));
    let center=vec2<i32>(uv*vec2<f32>(size));
    let z=q.z-max(0.0015*(1.-nl),0.0002);
    var v=0.;
    for(var y=-1;y<=1;y++) {
        for(var x=-1;x<=1;x++) {
            let t=clamp(center+vec2<i32>(x,y),vec2<i32>(0),size-1);
            v+=select(0.,1.,textureLoad(shadow_map,t,0).x>=z);
        }
    }
    return v/9.;
}
fn radial_half(x:f32)->f32 {return quantizeToF16(x);}
// Four six-vector records, same layout as the renderer's Light SSBO.
struct LightBank { rows:array<vec4<f32>,24>, }
@group(0) @binding(9) var<uniform> lights:LightBank;
@fragment fn fs_screen_light(@builtin(position) clip:vec4<f32>)->@location(0) vec4<f32>{
    let xy=vec2<i32>(clip.xy);
    let z=textureLoad(opaque_depth,xy,0);
    if z>=1. {return vec4<f32>(0.,0.,0.,1.);}
    let q=frame.raster_inverse*vec4<f32>(clip.xy*frame.screen.zw*vec2<f32>(2.,-2.)+vec2<f32>(-1.,1.),z,1.);
    let world=q.xyz/q.w;
    let vn=textureLoad(ssr_texture,xy,0).xyz;
    let n=transpose(mat3x3<f32>(frame.view[0].xyz,frame.view[1].xyz,frame.view[2].xyz))*vn;
    let norm=n/max(length(n),1e-8);
    var rgb=vec3<f32>(0.);
    for(var j=0u;j<24u;j+=6u){
        let pos=lights.rows[j]; let power=lights.rows[j+2u];
        let d=pos.xyz-world; let d2=max(dot(d,d),1e-4);
        if pos.w>0. && d2<pos.w*pos.w && lights.rows[j+1u].w<0.5 && power.w<0. {
            rgb+=power.rgb*(point_attenuation(d2,pos.w,lights.rows[j+3u].z)*max(dot(norm,d*inverseSqrt(d2)),0.));
        }
    }
    let nl=max(dot(norm,normalize(-frame.sun_dir.xyz)),0.);
    return vec4<f32>(rgb,mix(1.,sun_shadow(world,nl,clip.xy),frame.sun_color.w));
}
@fragment fn fs_outline(i:VertexOut)->@location(0) vec4<f32>{
    let n=normalize(i.normal);
    let t=dot(n,normalize(-frame.toon_dir.xyz))*0.495+0.5;
    let edge=textureSample(t_normal,s_material,material_uv(i.uv)).rgb;
    let ramp=textureSample(t_mr,s_material,vec2<f32>(t,select(0.5,2.5,material.raster.y>0.5)/3.)).rgb;
    let ink=select(material.emissive.rgb,edge,material.raster.y>0.5);
    let ambient=sh_irradiance(n)*frame.env.x/PI;
    return vec4<f32>(2.*(ink*ramp*frame.toon_color.rgb*frame.toon_dir.w+ambient),1.);
}
@fragment fn fs_main(i:VertexOut)->@location(0) vec4<f32>{
    let uv=material_uv(i.uv);
    let base=textureSample(t_base,s_material,uv)*material.base_color;
    let mr=textureSample(t_mr,s_material,uv);
    let emissive=textureSample(t_emissive,s_material,uv).rgb*material.emissive.rgb*material.emissive.a;
    let tn=decode_normal(textureSample(t_normal,s_material,uv));
    let occ=mix(1.,textureSample(t_occlusion,s_material,uv).r,material.params.w);
    if material.alpha.x==1. && base.a<material.alpha.y {discard;}
    let ng=normalize(i.normal); let t=normalize(i.tangent.xyz);
    let n=normalize(ng*tn.z+(t*tn.x+cross(ng,t)*i.tangent.w*tn.y)*material.params.z);
    let v=normalize(frame.camera_pos.xyz-i.world);
    let l=normalize(-frame.sun_dir.xyz); let h=normalize(l+v);
    let nl=max(dot(n,l),0.); let nv=max(dot(n,v),0.0001);
    let r=clamp(mr.g*material.params.y,0.045,1.); let metal=clamp(mr.b*material.params.x,0.,1.);
    let f=f_schlick(max(dot(v,h),0.),mix(vec3<f32>(0.04),base.rgb,metal));
    let spec=f*d_ggx(max(dot(n,h),0.),r*r)*v_smith_ggx_correlated(nv,nl,r*r);
    let diffuse=base.rgb*(1.-metal)*(1.-f)/PI;
    let baked=select(1.,i.baked_sun,i.baked_sun>=0.);
    let light=frame.sun_color.rgb*frame.sun_dir.w*nl*baked;
    var color=select((diffuse+spec)*light+diffuse*sh_irradiance(n)*frame.env.x*occ,base.rgb,material.alpha.z>0.5)+emissive;
    if material.surface.y==11. {color*=i.aux.rgb;}
    let fog=height_fog(i.world);
    color=mix(color,fog.rgb,fog.a);
    let alpha=select(1.,base.a,material.alpha.x>=2.);
    return vec4<f32>(select(color,color*alpha,material.alpha.x==4.),alpha);
}
