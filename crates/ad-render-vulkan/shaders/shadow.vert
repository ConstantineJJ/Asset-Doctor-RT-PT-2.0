#version 450
// ADR-0044: model depth as seen from the lamp (orthographic light matrix).
layout(location=0) in vec3 position;
// ADR-0068: place and turn of the drawn scene, as in mesh.vert.
layout(push_constant) uniform Push { mat4 light_view_projection; vec4 place; vec4 turn; } pc;
void main() {
    vec3 v=position;
    vec3 p=vec3(pc.turn.x*v.x+pc.turn.y*v.z,v.y,-pc.turn.y*v.x+pc.turn.x*v.z)*pc.place.w+pc.place.xyz;
    gl_Position=pc.light_view_projection*vec4(p,1.0);
}
