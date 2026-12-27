// SPDX-License-Identifier: MIT
export const watchLimit = 32;

/** The same conservative syntax is used for GDB watches and conditions. GDB also disables function calls. */
export function watchExpression(value: unknown): string {
    if (typeof value !== 'string' || !value.trim() || value.length > 4096 || /[\0\r\n]/.test(value)) {
        throw new Error('表达式无效。');
    }
    const text = value.trim();
    if (!/^[A-Za-z0-9_$\s.>\[\]()+*/%&|^!~?:<=\-]+$/.test(text)
        || /(?<![=!<>])=(?!=)|(?:[+*/%&|^\-]|<<|>>)=/.test(text)
        || /(?:\+\+|--|[A-Za-z0-9_$\]\)]\s*\(|\/\*|\/\/)/.test(text)) {
        throw new Error('Watch 支持只读变量、成员、数组和算术表达式。');
    }
    return text;
}

/** Do not replay arbitrary user-entered expressions or pointer dereferences on a later connection. */
export function canSaveWatch(value: unknown): value is string {
    return typeof value === 'string' && value.length <= 256
        && /^[a-zA-Z_]\w*(?:\.[a-zA-Z_]\w*|\[(?:0|[1-9]\d{0,4})\])*$/.test(value);
}
