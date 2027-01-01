#include <flutter/runtime_effect.glsl>

uniform vec2 uSize;
uniform vec4 uQuat;
uniform float uTanHalfHfov;
uniform vec4 uPano;
uniform vec4 uOrigin;
uniform sampler2D uTexture;

out vec4 fragColor;

const float PI = 3.14159265358979323846;

void main() {
    vec2 local = FlutterFragCoord().xy;
    vec2 normalized = local / uSize;
    float u = normalized.x * 2.0 - 1.0;
    float v = 1.0 - normalized.y * 2.0;
    float aspect = uSize.x / uSize.y;

    vec3 camera;
    if (uOrigin.w > 0.5) {
        // Cylindrical passes the actual horizontal FOV; rectilinear passes tan(hFOV/2).
        float hfov = uTanHalfHfov;
        float longitude = u * hfov * 0.5;
        float latitude = v * (hfov / aspect) * 0.5;
        camera = vec3(
            sin(longitude) * cos(latitude),
            sin(latitude),
            cos(longitude) * cos(latitude)
        );
    } else {
        camera = normalize(vec3(u * uTanHalfHfov, v * uTanHalfHfov / aspect, 1.0));
    }

    // Match the core's view-to-source quaternion rotation.
    vec3 q = uQuat.xyz;
    vec3 t = 2.0 * cross(q, camera);
    vec3 source = normalize(camera + uQuat.w * t + cross(q, t));

    float longitude = atan(source.x, source.z);
    float latitude = asin(clamp(source.y, -1.0, 1.0));

    float fullW = uPano.x;
    float fullH = uPano.y;
    float cropW = uPano.z;
    float cropH = uPano.w;
    bool wraps = uOrigin.z > 0.5;

    float xFull = (longitude / (2.0 * PI) + 0.5) * fullW;
    if (wraps) {
        xFull = mod(xFull, fullW);
    }
    float x = xFull - uOrigin.x;
    if (wraps) {
        if (x < 0.0) x += fullW;
        if (x >= fullW) x -= fullW;
    }
    float y = (0.5 - latitude / PI) * fullH - uOrigin.y;

    if (x < 0.0 || x > cropW || y < 0.0 || y > cropH) {
        fragColor = vec4(0.0, 0.0, 0.0, 1.0);
        return;
    }

    vec2 texCoord = vec2(x / cropW, y / cropH);
#ifdef IMPELLER_TARGET_OPENGLES
    // Impeller's OpenGLES backend samples textures with a flipped Y origin.
    texCoord.y = 1.0 - texCoord.y;
#endif
    fragColor = texture(uTexture, texCoord);
}
