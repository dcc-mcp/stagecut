"""Offline GPU plates. All planes carry frames from the repository recordings."""

import math
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

import cv2
import moderngl as gl
import numpy as np

ROOT = Path(__file__).resolve().parents[2]
OUT = Path(sys.argv[1])
OUT.mkdir(exist_ok=True, parents=True)
W, H = 3840, 2160
ctx = gl.create_standalone_context()
fb = ctx.simple_framebuffer((W, H))
fb.use()
vs = """
#version 330
in vec2 pos;
uniform mat4 mvp;
uniform vec2 extent;
out vec2 uv;
void main(){
    uv = vec2(pos.x, -pos.y)*0.5+0.5;
    gl_Position=mvp*vec4(pos*extent,0.,1.);
}
"""
fs = """
#version 330
uniform sampler2D source;
uniform float fade, aspect, shadow;
uniform vec2 crop,center;
in vec2 uv;
out vec4 color;
void main(){
    vec2 p=(uv-.5)*vec2(aspect,1.);
    vec2 q=abs(p)-vec2(aspect,1.)*.5+.028;
    float dist=length(max(q,0.))+min(max(q.x,q.y),0.)-.028;
    if(shadow>0.){
        color=vec4(.012,.041,.086,.52*fade*exp(-max(0.,dist+.086)*35.));
        return;
    }
    if(dist>0.) discard;
    vec3 a=texture(source,center+(uv-.5)*crop).rgb;
    a=mix(a,vec3(.87,.94,1.),.42*smoothstep(-.002,0.,dist));
    color=vec4(a*fade,1.);
}
"""
prog = ctx.program(vertex_shader=vs, fragment_shader=fs)
buf = ctx.buffer(np.array([[-1, -1], [1, -1], [-1, 1], [1, 1]], "f4").tobytes())
vao = ctx.simple_vertex_array(prog, buf, "pos")
ctx.enable(gl.BLEND)
ctx.blend_func = gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA


def image(name, second):
    cap = cv2.VideoCapture(str(ROOT / "assets/showcase" / (name + ".mp4")))
    cap.set(cv2.CAP_PROP_POS_MSEC, second * 1000)
    ok, img = cap.read()
    cap.release()
    if not ok:
        raise RuntimeError(name)
    img = cv2.cvtColor(img, cv2.COLOR_BGR2RGB)
    tex = ctx.texture((img.shape[1], img.shape[0]), 3, img.tobytes())
    tex.build_mipmaps()
    tex.repeat_x = tex.repeat_y = False
    return tex


M = "voxy-rig-capability-demo"
B = "voxy-blender-capability-demo"
HOU = "voxy-houdini22-capability-demo"
frames = [
    image(a, b)
    for a, b in [
        (M, 3),
        (B, 5.6),
        (HOU, 2.98),
        ("install-offline-skills", 3.1),
        ("browser-tutorial", 9.4),
        (M, 16.75),
        (B, 1.2),
        (M, 7.7),
        (HOU, 1.25),
    ]
]
projection = np.array(
    [[1.52 * 9 / 16, 0, 0, 0], [0, 1.52, 0, 0], [0, 0, -1.002, -0.2002], [0, 0, -1, 0]], float
)


def smooth(x):
    x = min(1, max(x, 0))
    return x * x * x * (10 + x * (-15 + 6 * x))


def plane(i, xyz, extent, angles, fade=1, crop=(0.97, 0.79), center=(0.5, 0.48)):
    a, b, c = angles
    x, y, z = xyz
    ca, cb, cc = np.cos(angles)
    sa, sb, sc = np.sin(angles)
    transform = np.eye(4)
    transform[:3, :3] = (
        np.array([[cc, -sc, 0], [sc, cc, 0], [0, 0, 1]])
        @ np.array([[cb, 0, sb], [0, 1, 0], [-sb, 0, cb]])
        @ np.array([[1, 0, 0], [0, ca, -sa], [0, sa, ca]])
    )
    frames[i % len(frames)].use()
    prog["crop"].value = crop
    prog["center"].value = center
    prog["fade"].value = fade
    prog["aspect"].value = extent[0] / extent[1]
    for shadow in [1, 0]:
        transform[:3, 3] = [x, y - 0.07 * shadow, z - 0.05 * shadow]
        prog["mvp"].write(np.ascontiguousarray((projection @ transform).T, "f4").tobytes())
        prog["extent"].value = (extent[0] + 0.13 * shadow, extent[1] + 0.13 * shadow)
        prog["shadow"].value = shadow
        vao.render(gl.TRIANGLE_STRIP)


def stack(t):
    fb.clear(0.946, 0.951, 0.945)
    open_up = smooth(t / 0.55)
    push = smooth((t - 0.57) / 0.43)
    for i in range(6, -1, -1):
        k = i - 3
        x = k * (0.14 + 1.06 * open_up) - 1.52 * (1 - open_up) + 3.55 * push
        z = -6.6 - 0.38 * i + 3.58 * push
        plane(
            i,
            (x, k * 0.31 * open_up - 0.45 + 0.34 * push, z),
            (3.56, 2.0),
            (-0.12 * (1 - push), -0.92 * (1 - push) + 0.24 * (1 - open_up), 0.115 * (1 - push)),
            1 - i * 0.037,
        )


def wall(t):
    fb.clear(0.026, 0.05, 0.086)
    push = smooth(t)
    for j in range(-2, 3):
        for i in range(-3, 4):
            x = 4.98 * i + 2.2 * (1 - push)
            y = 2.86 * j + 0.62 * (1 - push)
            ang = -0.39 * (1 - push)
            plane(
                1 + i + 3 * j,
                (x * math.cos(ang), y, -10.7 - x * math.sin(ang) + 8.68 * push),
                (2.415, 1.35),
                (0, ang, 0.06 * (1 - push)),
                1 if i == j == 0 else 0.74,
            )


def formats(t):
    fb.clear(0.947, 0.951, 0.948)
    split = smooth((t - 0.05) / 0.48)
    for i, (x, w) in enumerate([(4.1, 1.14), (1.17, 1.49), (-2.68, 3.28)]):
        plane(
            0,
            (x * split, 0.2, -5.7 - i * 0.13 - 0.4 * split),
            (3.28 * (1 - split) + w * split, 1.94),
            (0.13 * (1 - split), 0.85 * (1 - split) - 0.12 * t, 0),
            1,
            (0.74 * (1 - split) + 0.74 * w * split / 3.28, 0.76),
            (0.5, 0.51),
        )


for name, duration, draw in [("layers", 3, stack), ("wall", 2, wall), ("formats", 4, formats)]:
    out = OUT / (name + ".mp4")
    with TemporaryDirectory(dir=OUT) as tmp:
        staged = Path(tmp) / out.name
        with subprocess.Popen(
            [
                "ffmpeg",
                "-v",
                "error",
                "-n",
                "-f",
                "rawvideo",
                "-s",
                f"{W}x{H}",
                "-r",
                "60",
                "-pix_fmt",
                "rgb24",
                "-i",
                "pipe:0",
                "-vf",
                "vflip,format=yuv420p",
                "-c:v",
                "h264_nvenc",
                "-preset",
                "p5",
                "-cq",
                "14",
                "-b:v",
                "0",
                "-bf",
                "0",
                str(staged),
            ],
            stdin=subprocess.PIPE,
        ) as pipe:
            for frame in range(duration * 60):
                draw(frame / (duration * 60 - 1))
                pipe.stdin.write(fb.read(components=3, alignment=1))
            pipe.stdin.close()
            if pipe.wait():
                raise RuntimeError(out)
        staged.replace(out)
