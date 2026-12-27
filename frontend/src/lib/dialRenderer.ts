// 表盘的动态部分（弧线、指针、发光）由显卡着色器绘制，坐标系与 GaugeCluster 的 SVG viewBox 一致。
// 发光用解析公式算出，不经过 CSS filter，因此可以跟随屏幕刷新率而几乎不占 CPU。

export const VIEW_W = 900;
export const VIEW_H = 340;
export const DURATION_MS = 400;

type Rgb = [number, number, number];

export interface DialFrame {
  /** 9 个百分比：CPU 占用/频率/风扇/温度、GPU 同序、内存 */
  levels: number[];
  accent: Rgb;
  soft: Rgb;
  cpuTemp: Rgb;
  gpuTemp: Rgb;
}

/** 缓出过渡的中间值；t >= 1 时精确落在目标上 */
export function tween(from: number[], to: number[], t: number): number[] {
  if (t >= 1) return to;
  const eased = 1 - (1 - Math.max(0, t)) ** 3;
  return to.map((v, i) => from[i] + (v - from[i]) * eased);
}

const VERT = `attribute vec2 a; void main() { gl_Position = vec4(a, 0.0, 1.0); }`;

const FRAG = `
precision highp float;
uniform vec2 uSize;    // 画布像素
uniform float uScale;  // 每个 viewBox 单位的像素数
uniform float uL[9];
uniform vec3 uAccent, uSoft, uCpuTemp, uGpuTemp;

const float SIGMA = 5.0;
vec4 acc = vec4(0.0);

float cover(float inside) { return clamp(0.5 + inside * uScale, 0.0, 1.0); }

void over(vec3 c, float a) { acc = vec4(c * a, a) + acc * (1.0 - a); }

// 沿弧线的带符号角度（度）：起点为 0，dir 为 1 顺时针、-1 逆时针
float along(vec2 p, float start, float dir, float fill) {
  float a = mod(dir * (degrees(atan(p.y, p.x)) - start), 360.0);
  return a > fill + (360.0 - fill) * 0.5 ? a - 360.0 : a;
}

// 弧线：返回 (实体覆盖率, 发光强度)
vec2 band(vec2 p, float R, float w, float start, float dir, float fill) {
  if (fill <= 0.01) return vec2(0.0);
  float r = length(p);
  float a = along(p, start, dir, fill);
  float edge = radians(min(a, fill - a)) * r;
  float d = abs(r - R);
  float body = cover(w * 0.5 - d) * cover(edge);
  float glow = 0.65 * w * 0.4 / SIGMA * exp(-d * d / (2.0 * SIGMA * SIGMA))
    * smoothstep(-2.0 * SIGMA, 2.0 * SIGMA, edge);
  return vec2(body, glow);
}

// 分段弧线的段间隔
float dash(vec2 p, float R, float start, float dir, float on, float off) {
  float l = mod(radians(along(p, start, dir, 300.0)) * R, on + off);
  return cover(min(l, on - l));
}

void glowBand(vec2 p, float R, float w, float start, float dir, float fill) {
  vec2 b = band(p, R, w, start, dir, fill);
  over(uAccent, b.y);
  over(uAccent, b.x);
}

// 沿 +x 的梯形指针
void needle(vec2 p, float deg, float x0, float x1, float h0, float h1, float cap) {
  float t = radians(deg);
  vec2 q = vec2(cos(t) * p.x + sin(t) * p.y, -sin(t) * p.x + cos(t) * p.y);
  float h = mix(h0, h1, clamp((q.x - x0) / (x1 - x0), 0.0, 1.0));
  float inside = min(min(q.x - x0, x1 - q.x), h - abs(q.y));
  if (cap > 0.0) inside = max(inside, cap - length(q - vec2(x0, 0.0)));
  vec2 o = vec2(max(max(x0 - q.x, q.x - x1), 0.0), max(abs(q.y) - h, 0.0));
  over(uAccent, 0.3 * exp(-dot(o, o) / (2.0 * SIGMA * SIGMA)));
  over(uSoft, cover(inside));
}

void dial(vec2 p, float usage, float freq, float fan, float temp, float side, vec3 tempColor) {
  float r = length(p);
  if (r < 142.0) {
    float fill = usage * 2.56;
    over(uAccent, 0.22 * band(p, 127.0, 16.0, 142.0, 1.0, fill).x);
    glowBand(p, 122.0, 4.0, 142.0, 1.0, fill);
    float f = freq * 2.56;
    over(uSoft, band(p, 97.0, 13.0, 142.0, 1.0, f).x * dash(p, 97.0, 142.0, 1.0, 4.0, 1.6));
    needle(p, 142.0 + f, 84.0, 110.0, 1.5, 3.0, 0.0);
  }
  if (r > 125.0 && p.y > 60.0) glowBand(p, 146.0, 6.0, 126.0, -1.0, fan * 0.72);
  if (r > 170.0) {
    float s = side < 0.0 ? 155.0 : 25.0;
    float d = -side;
    over(tempColor, band(p, 183.0, 9.0, s, d, temp * 0.49).x * dash(p, 183.0, s, d, 14.0, 1.8));
  }
}

void main() {
  vec2 px = vec2(gl_FragCoord.x, uSize.y - gl_FragCoord.y);
  vec2 v = (px - uSize * 0.5) / uScale + vec2(${VIEW_W / 2}.0, ${VIEW_H / 2}.0);
  if (v.x < 345.0) dial(v - vec2(206.0, 168.0), uL[0], uL[1], uL[2], uL[3], -1.0, uCpuTemp);
  else if (v.x > 555.0) dial(v - vec2(694.0, 168.0), uL[4], uL[5], uL[6], uL[7], 1.0, uGpuTemp);
  else if (v.y > 180.0) {
    vec2 p = v - vec2(450.0, 290.0);
    float fill = uL[8] * 1.8;
    over(uAccent, 0.2 * band(p, 78.0, 16.0, 180.0, 1.0, fill).x);
    glowBand(p, 84.0, 5.0, 180.0, 1.0, fill);
    needle(p, 180.0 + fill, 0.0, 44.0, 4.0, 0.8, 4.0);
  }
  gl_FragColor = acc;
}`;

/** 返回绘制函数；显卡不可用时返回 null */
export function createDialRenderer(canvas: HTMLCanvasElement): ((f: DialFrame) => void) | null {
  const gl = canvas.getContext("webgl", { antialias: false, depth: false, powerPreference: "low-power" });
  if (!gl) return null;
  const program = gl.createProgram()!;
  for (const [type, src] of [
    [gl.VERTEX_SHADER, VERT],
    [gl.FRAGMENT_SHADER, FRAG],
  ] as const) {
    const shader = gl.createShader(type)!;
    gl.shaderSource(shader, src);
    gl.compileShader(shader);
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS) && !gl.isContextLost()) {
      console.error("表盘着色器编译失败", gl.getShaderInfoLog(shader));
      return null;
    }
    gl.attachShader(program, shader);
  }
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) return null;
  gl.useProgram(program);

  // 一个覆盖全画布的大三角形
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
  const a = gl.getAttribLocation(program, "a");
  gl.enableVertexAttribArray(a);
  gl.vertexAttribPointer(a, 2, gl.FLOAT, false, 0, 0);

  const u = (name: string) => gl.getUniformLocation(program, name);
  const loc = {
    size: u("uSize"),
    scale: u("uScale"),
    levels: u("uL"),
    accent: u("uAccent"),
    soft: u("uSoft"),
    cpuTemp: u("uCpuTemp"),
    gpuTemp: u("uGpuTemp"),
  };
  return (f) => {
    const { width, height } = canvas;
    gl.viewport(0, 0, width, height);
    gl.uniform2f(loc.size, width, height);
    gl.uniform1f(loc.scale, Math.min(width / VIEW_W, height / VIEW_H));
    gl.uniform1fv(loc.levels, f.levels);
    gl.uniform3fv(loc.accent, f.accent);
    gl.uniform3fv(loc.soft, f.soft);
    gl.uniform3fv(loc.cpuTemp, f.cpuTemp);
    gl.uniform3fv(loc.gpuTemp, f.gpuTemp);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  };
}
