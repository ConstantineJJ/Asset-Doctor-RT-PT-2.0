#version 450
layout(location=0) in vec3 world_position;
layout(location=1) in vec2 uv;
layout(location=2) in vec4 tint;
layout(location=3) in vec3 world_normal;
layout(location=4) in vec2 mr_uv;
layout(location=5) in vec2 normal_uv;
layout(location=6) in vec4 world_tangent;
layout(location=7) in vec2 ao_uv;
layout(location=8) in vec2 emissive_uv;
layout(set=1,binding=0) uniform texture2D base_color_image;
layout(set=1,binding=1) uniform sampler base_color_sampler;
layout(set=1,binding=2) uniform texture2D metallic_roughness_image;
layout(set=1,binding=3) uniform sampler metallic_roughness_sampler;
layout(set=1,binding=4) uniform texture2D normal_image;
layout(set=1,binding=5) uniform sampler normal_sampler;
layout(set=1,binding=6) uniform texture2D occlusion_image;
layout(set=1,binding=7) uniform sampler occlusion_sampler;
layout(set=1,binding=8) uniform texture2D emissive_image;
layout(set=1,binding=9) uniform sampler emissive_sampler;
layout(location=0) out vec4 color;
// ADR-0068 Viewports: one camera per Compare viewport (push turn.z = index + 1).
layout(set=0,binding=0,std140) uniform Frame { mat4 view_projection; vec4 eye_exposure; vec4 lighting; vec4 sky_zenith; vec4 sky_horizon; vec4 sky_ground; vec4 light_direction; vec4 light_color; mat4 light_view_projection; vec4 shadow; vec4 ibl; vec4 sh[9]; mat4 node_preview; vec4 light_position; mat4 viewport_view_projection[10]; vec4 viewport_eye[10]; mat4 viewport_light[10]; vec4 viewport_shadow[10]; } frame;
// ADR-0047 environment panorama (linear RGBA16F, prefiltered levels).
layout(set=0,binding=3) uniform texture2D environment_image;
layout(set=0,binding=4) uniform sampler environment_sampler;
layout(set=0,binding=1) uniform texture2D shadow_map;
layout(set=0,binding=2) uniform sampler shadow_sampler;
// ADR-0044: lit fraction from the lamp's depth map (3x3 PCF), 1 outside it.
// shadow: x strength (0 = off), y depth bias, z texel size, w normal offset.
// ADR-0084: viewport v > 0 of «Вьюпорты» reads its own tile with its own
// lamp matrix (viewport_shadow: left, top, side; w normal offset, 0 = none).
vec4 shadow_tile(int viewport) {
    return viewport>0?frame.viewport_shadow[viewport-1]:vec4(0.0,0.0,1.0,frame.shadow.w);
}
float lit_fraction(vec3 world, int viewport) {
    if (frame.shadow.x<=0.0) {return 1.0;}
    vec4 tile=shadow_tile(viewport);
    if (viewport>0 && tile.w<=0.0) {return 1.0;}
    mat4 light=viewport>0?frame.viewport_light[viewport-1]:frame.light_view_projection;
    vec4 c=light*vec4(world,1.0);
    vec3 n=c.xyz/c.w;
    vec2 local=n.xy*0.5+0.5;
    if (local.x<0.0 || local.y<0.0 || local.x>1.0 || local.y>1.0 || n.z>1.0 || n.z<0.0) {return 1.0;}
    vec2 uv=tile.xy+local*tile.z;
    // Filter taps stay inside the tile (a neighbour holds another model).
    vec2 lo=tile.xy+vec2(0.5*frame.shadow.z);
    vec2 hi=tile.xy+vec2(tile.z-0.5*frame.shadow.z);
    float sum=0.0;
    for (int x=-1;x<=1;x++) {
        for (int y=-1;y<=1;y++) {
            vec2 tap=clamp(uv+vec2(float(x),float(y))*frame.shadow.z,lo,hi);
            float depth=textureLod(sampler2D(shadow_map,shadow_sampler),tap,0.0).r;
            sum+=(n.z-frame.shadow.y<=depth)?1.0:0.0;
        }
    }
    return mix(1.0,sum/9.0,frame.shadow.x);
}
layout(push_constant) uniform Push { vec4 base_color; vec4 material; vec4 view; vec4 emissive; vec4 place; vec4 turn; } pc;
const float PI=3.14159265359;
// Scale first so tiny/large derivative normals do not underflow/overflow in dot.
vec3 unit_or(vec3 v,vec3 fallback) {
    if (any(isnan(v)) || any(isinf(v))) {return fallback;}
    float scale=max(max(abs(v.x),abs(v.y)),abs(v.z));
    if (scale<1e-30) {return fallback;}
    vec3 scaled=v/scale;
    return scaled*inversesqrt(dot(scaled,scaled));
}
vec3 perturbed_normal(vec3 n,vec3 texel,vec3 px,vec3 py,vec2 ux,vec2 uy) {
    vec3 t=vec3(0.0);
    vec3 b=vec3(0.0);
    if (abs(world_tangent.w)>0.5) {
        vec3 authored=unit_or(world_tangent.xyz,vec3(0.0));
        vec3 projected=authored-n*dot(n,authored);
        if (dot(projected,projected)>1e-12) {t=unit_or(projected,vec3(0.0));}
        b=cross(n,t)*sign(world_tangent.w);
    }
    if (dot(t,t)<0.5) {
        // Preview fallback, not MikkTSpace. Normalize derivative scales first.
        float us=max(max(abs(ux.x),abs(ux.y)),max(abs(uy.x),abs(uy.y)));
        float ps=max(max(max(abs(px.x),abs(px.y)),abs(px.z)),max(max(abs(py.x),abs(py.y)),abs(py.z)));
        if (isnan(us) || isinf(us) || isnan(ps) || isinf(ps) || us<1e-30 || ps<1e-30) {return n;}
        vec2 dx=ux/us;
        vec2 dy=uy/us;
        float det=dx.x*dy.y-dx.y*dy.x;
        if (abs(det)<1e-8) {return n;}
        vec3 a=px/ps;
        vec3 c=py/ps;
        vec3 raw_t=unit_or((a*dy.y-c*dx.y)*sign(det),vec3(0.0));
        vec3 raw_b=unit_or((c*dx.x-a*dy.x)*sign(det),vec3(0.0));
        vec3 projected=raw_t-n*dot(n,raw_t);
        if (dot(projected,projected)<1e-12) {return n;}
        t=unit_or(projected,vec3(0.0));
        float orientation=dot(cross(n,t),raw_b);
        if (dot(t,t)<0.5 || abs(orientation)<1e-6) {return n;}
        b=cross(n,t)*sign(orientation);
    }
    vec3 ts=texel*2.0-1.0;
    ts.xy*=pc.material.w;
    ts=unit_or(ts,vec3(0.0,0.0,1.0));
    return unit_or(t*ts.x+b*ts.y+n*ts.z,n);
}
// ADR-0040 environment light: the sky gradient as a hemisphere light (an
// approximation, not IBL). Colours are already linear; w of zenith = strength.
vec3 sky_color(float y) {
    if (y>=0.0) {return mix(frame.sky_horizon.rgb,frame.sky_zenith.rgb,pow(clamp(y,0.0,1.0),0.55));}
    return mix(frame.sky_horizon.rgb,frame.sky_ground.rgb,pow(clamp(-y,0.0,1.0),0.35));
}
vec3 environment_light(vec3 base,vec3 n,vec3 v,float metal,float rough,vec3 f0) {
    vec3 above=(frame.sky_zenith.rgb+frame.sky_horizon.rgb)*0.5;
    vec3 below=(frame.sky_ground.rgb+frame.sky_horizon.rgb)*0.5;
    vec3 irradiance=mix(below,above,clamp(n.y*0.5+0.5,0.0,1.0));
    float nv=clamp(dot(n,v),0.0,1.0);
    vec3 fresnel=f0+(max(vec3(1.0-rough),f0)-f0)*pow(1.0-nv,5.0);
    vec3 reflected=mix(sky_color(reflect(-v,n).y),irradiance,rough);
    return ((vec3(1.0)-fresnel)*(1.0-metal)*base*irradiance+fresnel*reflected)*frame.sky_zenith.w;
}
// ADR-0047 image based lighting from the shown panorama: irradiance from
// nine SH coefficients, reflections from the GGX-prefiltered level chosen by
// roughness, split-sum with the analytic environment BRDF (Karis). Lookups
// turn by the panorama yaw exactly like the sky pass.
vec3 environment_direction(vec3 d) {
    float c=cos(frame.ibl.z);
    float s=sin(frame.ibl.z);
    return vec3(c*d.x-s*d.z,d.y,s*d.x+c*d.z);
}
vec3 sh_irradiance(vec3 n) {
    float x=n.x;
    float y=n.y;
    float z=n.z;
    vec3 e=frame.sh[0].rgb*0.282095
        +frame.sh[1].rgb*(0.488603*y)+frame.sh[2].rgb*(0.488603*z)+frame.sh[3].rgb*(0.488603*x)
        +frame.sh[4].rgb*(1.092548*x*y)+frame.sh[5].rgb*(1.092548*y*z)
        +frame.sh[6].rgb*(0.315392*(3.0*z*z-1.0))+frame.sh[7].rgb*(1.092548*x*z)
        +frame.sh[8].rgb*(0.546274*(x*x-y*y));
    return max(e,vec3(0.0));
}
vec3 image_light(vec3 base,vec3 n,vec3 v,float metal,float rough,vec3 f0,float occlusion) {
    float nv=clamp(dot(n,v),0.0,1.0);
    vec4 c0=vec4(-1.0,-0.0275,-0.572,0.022);
    vec4 c1=vec4(1.0,0.0425,1.04,-0.04);
    vec4 r=rough*c0+c1;
    float a004=min(r.x*r.x,exp2(-9.28*nv))*r.x+r.y;
    vec2 ab=vec2(-1.04,1.04)*a004+r.zw;
    vec3 specular_weight=f0*ab.x+ab.y;
    vec3 d=environment_direction(reflect(-v,n));
    vec2 uv=vec2(atan(d.x,-d.z)/(2.0*PI)+0.5,acos(clamp(d.y,-1.0,1.0))/PI);
    vec3 prefiltered=textureLod(sampler2D(environment_image,environment_sampler),uv,rough*frame.ibl.y).rgb;
    vec3 irradiance=sh_irradiance(environment_direction(n));
    vec3 diffuse=(vec3(1.0)-specular_weight)*(1.0-metal)*base*irradiance/PI;
    return (diffuse+prefiltered*specular_weight)*occlusion*frame.ibl.x;
}
// Point lamp (w > 0): direction towards it and inverse-square falloff,
// 1 at the reference distance w; otherwise the sun-like direction.
vec3 lamp_direction(vec3 world) {
    if (frame.light_position.w<=0.0) {return frame.light_direction.xyz;}
    return unit_or(frame.light_position.xyz-world,frame.light_direction.xyz);
}
float lamp_falloff(vec3 world) {
    if (frame.light_position.w<=0.0) {return 1.0;}
    vec3 d=frame.light_position.xyz-world;
    return min(frame.light_position.w*frame.light_position.w/max(dot(d,d),1e-12),16.0);
}
vec3 direct_pbr(vec3 base,vec3 n,vec2 mr,vec3 v,float occlusion,vec3 emission,float lit) {
    vec3 l=lamp_direction(world_position);
    lit*=lamp_falloff(world_position);
    vec3 h=unit_or(v+l,n);
    float nv=max(dot(n,v),0.00001);
    float nl=max(dot(n,l),0.0);
    float nh=max(dot(n,h),0.0);
    float vh=clamp(dot(v,h),0.0,1.0);
    float metal=mr.x;
    float rough=max(mr.y,0.045);
    float alpha=rough*rough;
    float a2=alpha*alpha;
    vec3 f0=mix(vec3(0.04),base,metal);
    vec3 fresnel=f0+(vec3(1.0)-f0)*pow(1.0-vh,5.0);
    float denominator=1.0+nh*nh*(a2-1.0);
    float distribution=a2/(PI*denominator*denominator);
    float visibility=0.5/max(nl*sqrt(nv*nv*(1.0-a2)+a2)+nv*sqrt(nl*nl*(1.0-a2)+a2),0.000001);
    vec3 diffuse=(vec3(1.0)-fresnel)*(1.0-metal)*base/PI;
    vec3 specular=fresnel*distribution*visibility;
    // Inspection fill is an explicit approximation; no environment is sampled.
    vec3 radiance=(diffuse+specular)*nl*frame.lighting.x*frame.light_color.rgb*lit+((1.0-metal)*base+f0)*frame.lighting.y*occlusion;
    if (frame.sky_zenith.w>0.0) {radiance+=environment_light(base,n,v,metal,rough,f0)*occlusion;}
    if (frame.ibl.x>0.0) {radiance+=image_light(base,n,v,metal,rough,f0,occlusion);}
    vec3 exposed=max((radiance+emission)*exp2(frame.eye_exposure.w),vec3(0.0));
    return exposed/(vec3(1.0)+exposed);
}
// Work-Tree colour mark: view.z = r + 256 g + 65536 b (sRGB bytes), view.w =
// opacity. Mixed in the output space (encoded when the shader encodes).
vec3 work_tree_tint(vec3 c,uint flags) {
    if (pc.view.w<=0.0) {return c;}
    float packed=pc.view.z;
    vec3 tint=vec3(mod(packed,256.0),mod(floor(packed/256.0),256.0),floor(packed/65536.0))/255.0;
    if ((flags&4u)==0u) {tint=mix(tint/12.92,pow((tint+0.055)/1.055,vec3(2.4)),greaterThan(tint,vec3(0.04045)));}
    return mix(c,tint,pc.view.w);
}
void main() {
    vec3 px=dFdx(world_position);
    vec3 py=dFdy(world_position);
    vec2 normal_dx=dFdx(normal_uv);
    vec2 normal_dy=dFdy(normal_uv);
    vec3 face=cross(px,py);
    vec3 n=face;
    n/=max(length(n),0.00000001);
    // ADR-0067 surface shading: 0 smooth (vertex normals), 1 flat (the
    // triangle's own normal), 2 hybrid (smooth within 25 degrees of the
    // face, flat past 45, blended between). Without vertex normals: flat.
    vec3 smooth_n=unit_or(world_normal,vec3(0.0));
    bool has_smooth=dot(smooth_n,smooth_n)>0.5;
    vec3 face_n=(has_smooth && dot(n,smooth_n)<0.0)?-n:n;
    uint surface_mode=uint(frame.lighting.w+0.5);
    vec3 shade_n=face_n;
    if (has_smooth && surface_mode==0u) {
        shade_n=smooth_n;
    } else if (has_smooth && surface_mode==2u) {
        float agree=smoothstep(0.7071,0.9063,dot(face_n,smooth_n));
        shade_n=unit_or(mix(face_n,smooth_n,agree),face_n);
    }
    // Normal offset towards the lamp side keeps lit faces out of their own shadow.
    vec3 to_lamp=lamp_direction(world_position);
    float toward=dot(n,to_lamp)>=0.0?1.0:-1.0;
    int shadow_view=int(pc.turn.z+0.5);
    float lit=lit_fraction(world_position+n*toward*shadow_tile(shadow_view).w,shadow_view);
    vec3 light=vec3(0.25)+0.75*abs(dot(shade_n,to_lamp))*frame.light_color.rgb*lit*lamp_falloff(world_position);
    vec4 base=pc.base_color*tint;
    uint flags=uint(pc.view.x);
    if ((flags&2u)!=0u) {base*=texture(sampler2D(base_color_image,base_color_sampler),uv);}
    vec3 linear=max(base.rgb*light,vec3(0.0));
    bool raw=false;
    if ((flags&1u)!=0u) {
        vec2 mr=pc.material.xy;
        if ((flags&8u)!=0u) {
            // glTF data texture is linear: B=metal, G=roughness; ignore R/A.
            mr*=texture(sampler2D(metallic_roughness_image,metallic_roughness_sampler),mr_uv).bg;
        }
        int viewport=int(pc.turn.z+0.5);
        vec3 eye=viewport>0?frame.viewport_eye[viewport-1].xyz:frame.eye_exposure.xyz;
        vec3 v=unit_or(eye-world_position,vec3(0.0,0.0,1.0));
        vec3 surface=(has_smooth || surface_mode==1u)?shade_n:vec3(0.0);
        if (dot(surface,surface)<0.5) {
            // No authored normal: use a view-facing geometric frame for this
            // two-sided preview rather than flipping its UV axes after mapping.
            surface=unit_or(face,vec3(0.0,1.0,0.0));
            if (dot(surface,v)<0.0) {surface=-surface;}
        }
        float side=dot(surface,v)<0.0?-1.0:1.0;
        if ((flags&16u)!=0u) {
            // Sample before per-fragment frame fallback and alpha discard.
            vec3 texel=texture(sampler2D(normal_image,normal_sampler),normal_uv).rgb;
            surface=perturbed_normal(surface,texel,px,py,normal_dx,normal_dy);
        }
        float occlusion=1.0;
        if ((flags&32u)!=0u) {
            occlusion=mix(1.0,texture(sampler2D(occlusion_image,occlusion_sampler),ao_uv).r,pc.view.y);
        }
        vec3 emission=vec3(0.0);
        if ((flags&64u)!=0u) {
            // Hardware SRGB decode of RGB; emission alpha never affects coverage.
            emission=pc.emissive.rgb*texture(sampler2D(emissive_image,emissive_sampler),emissive_uv).rgb;
        }
        linear=direct_pbr(base.rgb,surface*side,mr,v,occlusion,emission,lit);
        // ADR-0042 render channels: data values are shown as they are.
        uint channel=uint(frame.lighting.z+0.5);
        if (channel==1u) {linear=surface*side*0.5+0.5; raw=true;}
        else if (channel==2u) {
            float checker=mod(floor(uv.x*8.0)+floor(uv.y*8.0),2.0);
            linear=vec3(fract(uv),0.0)*(0.7+0.3*checker); raw=true;
        }
        else if (channel==3u) {linear=base.rgb;}
        else if (channel==4u) {linear=vec3(mr.x); raw=true;}
        else if (channel==5u) {linear=vec3(mr.y); raw=true;}
        else if (channel==6u) {linear=vec3(occlusion); raw=true;}
        else if (channel==7u) {linear=emission;}
    }
    if (pc.material.z>=0.0 && base.a<pc.material.z) {discard;}
    if ((flags&128u)!=0u) {color=vec4(1.0,0.72,0.2,1.0); return;}
    vec3 display=linear;
    // Bit 256: glTF BLEND, the material alpha blends over what is behind.
    float alpha=(flags&256u)!=0u?clamp(base.a,0.0,1.0):1.0;
    if (raw) {color=vec4(work_tree_tint(clamp(display,0.0,1.0),flags),alpha); return;}
    if ((flags&4u)!=0u) {
        display=mix(12.92*linear,1.055*pow(linear,vec3(1.0/2.4))-0.055,greaterThan(linear,vec3(0.0031308)));
    }
    color=vec4(work_tree_tint(display,flags),alpha);
}
