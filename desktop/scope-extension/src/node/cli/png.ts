// SPDX-License-Identifier: MIT
import { deflateSync, inflateSync } from 'zlib';
import { CliError } from './errors';

/** Decoded image: 8-bit RGB, row-major. */
export interface RgbImage { width: number; height: number; rgb: Uint8Array }

const SIGNATURE = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
const CHANNELS: Record<number, number> = { 0: 1, 2: 3, 3: 1, 4: 2, 6: 4 };
const MAX_PIXELS = 4096 * 4096;

function paeth(a: number, b: number, c: number): number {
    const p = a + b - c, pa = Math.abs(p - a), pb = Math.abs(p - b), pc = Math.abs(p - c);
    return pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
}

const badImage = (message: string): CliError => new CliError('badImage', `无法解析显存图像：${message}`);

/** Non-interlaced PNG (grayscale, RGB, palette, with or without alpha; 1–8 bit) to RGB. */
export function decodePng(png: Buffer): RgbImage {
    if (png.length < 33 || !png.subarray(0, 8).equals(SIGNATURE)) throw badImage('不是 PNG。');
    let offset = 8, width = 0, height = 0, depth = 0, color = -1, interlace = 0;
    let palette: Buffer | undefined;
    const data: Buffer[] = [];
    while (offset + 8 <= png.length) {
        const length = png.readUInt32BE(offset);
        const type = png.toString('latin1', offset + 4, offset + 8);
        const body = png.subarray(offset + 8, offset + 8 + length);
        if (body.length !== length) throw badImage('数据被截断。');
        if (type === 'IHDR') {
            width = body.readUInt32BE(0); height = body.readUInt32BE(4); depth = body[8]; color = body[9]; interlace = body[12];
        } else if (type === 'PLTE') palette = body;
        else if (type === 'IDAT') data.push(body);
        else if (type === 'IEND') break;
        offset += 12 + length;
    }
    const channels = CHANNELS[color];
    if (!channels || !width || !height || width * height > MAX_PIXELS) throw badImage('尺寸或颜色类型不受支持。');
    if (interlace) throw badImage('不支持隔行扫描。');
    if (![1, 2, 4, 8].includes(depth)) throw badImage(`不支持 ${depth} 位深度。`);
    const bitsPerPixel = channels * depth;
    const stride = Math.ceil(width * bitsPerPixel / 8);
    const step = Math.max(1, bitsPerPixel >> 3);
    const raw = inflateSync(Buffer.concat(data));
    if (raw.length < (stride + 1) * height) throw badImage('像素数据不完整。');
    const rows = Buffer.alloc(stride * height);
    for (let y = 0; y < height; y++) {
        const filter = raw[y * (stride + 1)];
        const source = raw.subarray(y * (stride + 1) + 1, (y + 1) * (stride + 1));
        const row = rows.subarray(y * stride, (y + 1) * stride);
        const above = y ? rows.subarray((y - 1) * stride, y * stride) : undefined;
        for (let x = 0; x < stride; x++) {
            const left = x >= step ? row[x - step] : 0, up = above ? above[x] : 0, corner = above && x >= step ? above[x - step] : 0;
            const predictor = filter === 0 ? 0 : filter === 1 ? left : filter === 2 ? up : filter === 3 ? (left + up) >> 1 : filter === 4 ? paeth(left, up, corner) : -1;
            if (predictor < 0) throw badImage(`未知的行过滤 ${filter}。`);
            row[x] = (source[x] + predictor) & 0xff;
        }
    }
    const sample = (row: Buffer, index: number): number => {
        if (depth === 8) return row[index];
        const bit = index * depth;
        const value = (row[bit >> 3] >> (8 - depth - (bit & 7))) & ((1 << depth) - 1);
        return color === 3 ? value : Math.round(value * 255 / ((1 << depth) - 1));
    };
    const rgb = new Uint8Array(width * height * 3);
    for (let y = 0; y < height; y++) {
        const row = rows.subarray(y * stride, (y + 1) * stride);
        for (let x = 0; x < width; x++) {
            const target = (y * width + x) * 3;
            if (color === 3) {
                const entry = sample(row, x) * 3;
                if (!palette || entry + 2 >= palette.length) throw badImage('调色板索引越界。');
                rgb[target] = palette[entry]; rgb[target + 1] = palette[entry + 1]; rgb[target + 2] = palette[entry + 2];
            } else if (color === 0 || color === 4) {
                rgb.fill(sample(row, x * channels), target, target + 3);
            } else {
                for (let c = 0; c < 3; c++) rgb[target + c] = sample(row, x * channels + c);
            }
        }
    }
    return { width, height, rgb };
}

const CRC_TABLE = (() => {
    const table = new Int32Array(256);
    for (let n = 0; n < 256; n++) {
        let c = n;
        for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
        table[n] = c;
    }
    return table;
})();

function crc32(bytes: Buffer): number {
    let crc = -1;
    for (const byte of bytes) crc = CRC_TABLE[(crc ^ byte) & 0xff] ^ (crc >>> 8);
    return (crc ^ -1) >>> 0;
}

function chunk(type: string, body: Buffer): Buffer {
    const head = Buffer.alloc(8);
    head.writeUInt32BE(body.length, 0);
    head.write(type, 4, 'latin1');
    const crc = Buffer.alloc(4);
    crc.writeUInt32BE(crc32(Buffer.concat([head.subarray(4), body])), 0);
    return Buffer.concat([head, body, crc]);
}

/** 8-bit RGB PNG; grayscale when every pixel is gray. */
export function encodePng(image: RgbImage): Buffer {
    const { width, height, rgb } = image;
    let gray = true;
    for (let i = 0; i < rgb.length && gray; i += 3) gray = rgb[i] === rgb[i + 1] && rgb[i] === rgb[i + 2];
    const channels = gray ? 1 : 3;
    const raw = Buffer.alloc((width * channels + 1) * height);
    for (let y = 0; y < height; y++) {
        const base = y * (width * channels + 1) + 1;
        for (let x = 0; x < width; x++) {
            const pixel = (y * width + x) * 3;
            if (gray) raw[base + x] = rgb[pixel];
            else { raw[base + x * 3] = rgb[pixel]; raw[base + x * 3 + 1] = rgb[pixel + 1]; raw[base + x * 3 + 2] = rgb[pixel + 2]; }
        }
    }
    const header = Buffer.alloc(13);
    header.writeUInt32BE(width, 0); header.writeUInt32BE(height, 4);
    header[8] = 8; header[9] = gray ? 0 : 2;
    return Buffer.concat([SIGNATURE, chunk('IHDR', header), chunk('IDAT', deflateSync(raw, { level: 9 })), chunk('IEND', Buffer.alloc(0))]);
}

/** Nearest-neighbour enlargement by an integer factor. */
export function scaleImage(image: RgbImage, factor: number): RgbImage {
    if (factor <= 1) return image;
    const width = image.width * factor, height = image.height * factor;
    const rgb = new Uint8Array(width * height * 3);
    for (let y = 0; y < height; y++) {
        for (let x = 0; x < width; x++) {
            const from = (Math.floor(y / factor) * image.width + Math.floor(x / factor)) * 3, to = (y * width + x) * 3;
            rgb[to] = image.rgb[from]; rgb[to + 1] = image.rgb[from + 1]; rgb[to + 2] = image.rgb[from + 2];
        }
    }
    return { width, height, rgb };
}

export type PreviewStyle = 'braille' | 'blocks' | 'color';

const luminance = (rgb: Uint8Array, index: number): number => 0.2126 * rgb[index] + 0.7152 * rgb[index + 1] + 0.0722 * rgb[index + 2];

/** Lit-pixel grid reduced by `factor` (a cell is lit when any of its pixels is). */
function litGrid(image: RgbImage, factor: number): { width: number; height: number; lit: (x: number, y: number) => boolean } {
    const width = Math.ceil(image.width / factor), height = Math.ceil(image.height / factor);
    const cells = new Uint8Array(width * height);
    for (let y = 0; y < image.height; y++) {
        for (let x = 0; x < image.width; x++) {
            if (luminance(image.rgb, (y * image.width + x) * 3) >= 128) cells[Math.floor(y / factor) * width + Math.floor(x / factor)] = 1;
        }
    }
    return { width, height, lit: (x, y) => x < width && y < height && cells[y * width + x] === 1 };
}

const BRAILLE_BITS = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];

/**
 * Character-art preview at most `columns` wide. `braille` packs 2×4 pixels
 * per character, `blocks` 1×2 with half blocks, `color` 1×2 with 24-bit colour.
 */
export function previewLines(image: RgbImage, style: PreviewStyle, columns: number): string[] {
    const perColumn = style === 'braille' ? 2 : 1;
    const factor = Math.max(1, Math.ceil(image.width / perColumn / Math.max(8, columns)));
    if (style === 'color') {
        const width = Math.ceil(image.width / factor), height = Math.ceil(image.height / factor);
        const pick = (x: number, y: number): [number, number, number] => {
            const px = Math.min(image.width - 1, x * factor), py = Math.min(image.height - 1, y * factor);
            const index = (py * image.width + px) * 3;
            return [image.rgb[index], image.rgb[index + 1], image.rgb[index + 2]];
        };
        const lines: string[] = [];
        for (let y = 0; y < height; y += 2) {
            let line = '';
            for (let x = 0; x < width; x++) {
                const top = pick(x, y), bottom = y + 1 < height ? pick(x, y + 1) : [0, 0, 0];
                line += `\x1b[38;2;${top.join(';')}m\x1b[48;2;${bottom.join(';')}m▀`;
            }
            lines.push(line + '\x1b[0m');
        }
        return lines;
    }
    const grid = litGrid(image, factor);
    const lines: string[] = [];
    if (style === 'braille') {
        for (let y = 0; y < grid.height; y += 4) {
            let line = '';
            for (let x = 0; x < grid.width; x += 2) {
                let bits = 0;
                for (let dy = 0; dy < 4; dy++) for (let dx = 0; dx < 2; dx++) if (grid.lit(x + dx, y + dy)) bits |= BRAILLE_BITS[dy][dx];
                line += String.fromCharCode(0x2800 + bits);
            }
            lines.push(line);
        }
        return lines;
    }
    for (let y = 0; y < grid.height; y += 2) {
        let line = '';
        for (let x = 0; x < grid.width; x++) {
            const top = grid.lit(x, y), bottom = grid.lit(x, y + 1);
            line += top && bottom ? '█' : top ? '▀' : bottom ? '▄' : ' ';
        }
        lines.push(line.replace(/ +$/, ''));
    }
    return lines;
}
