/* CrummyMaterials perspective transform helpers (no dependencies). */
(function () {
  'use strict';

  // Solve A x = b by Gauss-Jordan elimination with partial pivoting.
  // A is an n x n array of rows (modified in place), b is length n.
  function solveLinear(A, b) {
    const n = b.length;
    for (let col = 0; col < n; col++) {
      let pivot = col;
      for (let row = col + 1; row < n; row++) {
        if (Math.abs(A[row][col]) > Math.abs(A[pivot][col])) pivot = row;
      }
      if (Math.abs(A[pivot][col]) < 1e-12) return null;
      if (pivot !== col) {
        const tmpRow = A[col];
        A[col] = A[pivot];
        A[pivot] = tmpRow;
        const tmpB = b[col];
        b[col] = b[pivot];
        b[pivot] = tmpB;
      }
      const diag = A[col][col];
      for (let row = 0; row < n; row++) {
        if (row === col) continue;
        const factor = A[row][col] / diag;
        if (!factor) continue;
        for (let c = col; c < n; c++) A[row][c] -= factor * A[col][c];
        b[row] -= factor * b[col];
      }
    }
    const out = new Array(n);
    for (let i = 0; i < n; i++) out[i] = b[i] / A[i][i];
    return out;
  }

  // Homography H (row-major 3 x 3, H[8] = 1) mapping the unit square to quad.
  // Quad order: TL (0,0), TR (1,0), BR (1,1), BL (0,1).
  function homographyFromUnitSquare(quad) {
    if (!Array.isArray(quad) || quad.length !== 4) return null;
    if (!isConvexQuad(quad, 1e-9)) return null;
    const maps = [
      [0, 0, quad[0]],
      [1, 0, quad[1]],
      [1, 1, quad[2]],
      [0, 1, quad[3]],
    ];
    const A = [];
    const b = [];
    for (const [u, v, point] of maps) {
      if (!point || !Number.isFinite(point[0]) || !Number.isFinite(point[1])) return null;
      const x = point[0];
      const y = point[1];
      A.push([u, v, 1, 0, 0, 0, -u * x, -v * x]);
      b.push(x);
      A.push([0, 0, 0, u, v, 1, -u * y, -v * y]);
      b.push(y);
    }
    const sol = solveLinear(A, b);
    if (!sol) return null;
    return [sol[0], sol[1], sol[2], sol[3], sol[4], sol[5], sol[6], sol[7], 1];
  }

  function project(H, u, v) {
    if (!H) return null;
    const w = H[6] * u + H[7] * v + H[8];
    if (Math.abs(w) < 1e-12) return null;
    return [
      (H[0] * u + H[1] * v + H[2]) / w,
      (H[3] * u + H[4] * v + H[5]) / w,
    ];
  }

  // Absolute area of a quad (shoelace formula).
  function quadArea(quad) {
    if (!Array.isArray(quad) || quad.length !== 4) return 0;
    let sum = 0;
    for (let i = 0; i < 4; i++) {
      const a = quad[i];
      const b = quad[(i + 1) % 4];
      if (!a || !b) return 0;
      sum += a[0] * b[1] - b[0] * a[1];
    }
    return Math.abs(sum) * 0.5;
  }

  // A quad is valid when it is convex in consistent winding (CW or CCW).
  function isConvexQuad(quad, eps = 1e-6) {
    if (!Array.isArray(quad) || quad.length !== 4) return false;
    for (const p of quad) {
      if (!p || !Number.isFinite(p[0]) || !Number.isFinite(p[1])) return false;
    }
    let sign = 0;
    for (let i = 0; i < 4; i++) {
      const a = quad[i];
      const b = quad[(i + 1) % 4];
      const c = quad[(i + 2) % 4];
      const cross = (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]);
      if (Math.abs(cross) < eps) return false;
      const current = cross > 0 ? 1 : -1;
      if (sign === 0) sign = current;
      else if (current !== sign) return false;
    }
    return true;
  }

  // Inverse-map a square output through the quad and sample the source canvas.
  // sampler: { data: Uint8ClampedArray RGBA, sw, sh, scaleX, scaleY }
  // samples: 1 or 2 (2 = 2 x 2 supersampling for downscaled exports).
  function renderWarp(outCtx, sampler, quad, outW, outH, samples = 1) {
    outW = Math.max(1, Math.round(outW));
    outH = Math.max(1, Math.round(outH));
    samples = samples >= 2 ? 2 : 1;
    const image = outCtx.createImageData(outW, outH);
    const dst = image.data;
    const H = homographyFromUnitSquare(quad);
    if (!H) {
      outCtx.putImageData(image, 0, 0);
      return false;
    }
    const src = sampler.data;
    const sw = sampler.sw;
    const sh = sampler.sh;
    const scaleX = sampler.scaleX;
    const scaleY = sampler.scaleY;
    const invSamples = 1 / (samples * samples);
    const maxX = sw - 1;
    const maxY = sh - 1;
    const h0 = H[0], h1 = H[1], h2 = H[2], h3 = H[3], h4 = H[4];
    const h5 = H[5], h6 = H[6], h7 = H[7];
    let di = 0;
    for (let py = 0; py < outH; py++) {
      for (let px = 0; px < outW; px++) {
        let r = 0, g = 0, b = 0;
        for (let sy = 0; sy < samples; sy++) {
          const v = (py + (sy + 0.5) / samples) / outH;
          for (let sx = 0; sx < samples; sx++) {
            const u = (px + (sx + 0.5) / samples) / outW;
            const w = h6 * u + h7 * v + 1;
            let fx = ((h0 * u + h1 * v + h2) / w) * scaleX - 0.5;
            let fy = ((h3 * u + h4 * v + h5) / w) * scaleY - 0.5;
            let x0 = Math.floor(fx);
            let y0 = Math.floor(fy);
            const tx = fx - x0;
            const ty = fy - y0;
            let x1 = x0 + 1;
            let y1 = y0 + 1;
            if (x0 < 0) x0 = 0;
            if (x1 < 0) x1 = 0;
            if (x0 > maxX) x0 = maxX;
            if (x1 > maxX) x1 = maxX;
            if (y0 < 0) y0 = 0;
            if (y1 < 0) y1 = 0;
            if (y0 > maxY) y0 = maxY;
            if (y1 > maxY) y1 = maxY;
            const i00 = (y0 * sw + x0) * 4;
            const i10 = (y0 * sw + x1) * 4;
            const i01 = (y1 * sw + x0) * 4;
            const i11 = (y1 * sw + x1) * 4;
            const w00 = (1 - tx) * (1 - ty);
            const w10 = tx * (1 - ty);
            const w01 = (1 - tx) * ty;
            const w11 = tx * ty;
            r += src[i00] * w00 + src[i10] * w10 + src[i01] * w01 + src[i11] * w11;
            g += src[i00 + 1] * w00 + src[i10 + 1] * w10 + src[i01 + 1] * w01 + src[i11 + 1] * w11;
            b += src[i00 + 2] * w00 + src[i10 + 2] * w10 + src[i01 + 2] * w01 + src[i11 + 2] * w11;
          }
        }
        dst[di] = Math.round(r * invSamples);
        dst[di + 1] = Math.round(g * invSamples);
        dst[di + 2] = Math.round(b * invSamples);
        dst[di + 3] = 255;
        di += 4;
      }
    }
    outCtx.putImageData(image, 0, 0);
    return true;
  }

  window.CrummyMaterialsPerspective = {
    homographyFromUnitSquare,
    project,
    quadArea,
    isConvexQuad,
    renderWarp,
  };
})();
