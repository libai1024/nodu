// SPDX-License-Identifier: MIT
// Loads compiled browser modules into a VM with stubbed Theia imports and renders function
// components with deterministic hooks. Child components without hooks are expanded in place.
'use strict';
const fs = require('node:fs'), path = require('node:path'), vm = require('node:vm');

const lib = path.join(__dirname, '../../lib');

function createReact(state) {
    const same = (a, b) => a && b && a.length === b.length && a.every((v, i) => Object.is(v, b[i]));
    return {
        __esModule: true, Fragment: 'fragment',
        createElement: (type, props, ...children) => ({ type, props: { ...props, children } }),
        createRef: () => ({ current: null }),
        useState(initial) {
            const i = state.cursor++;
            if (!(i in state.slots)) state.slots[i] = typeof initial === 'function' ? initial() : initial;
            return [state.slots[i], value => { state.slots[i] = typeof value === 'function' ? value(state.slots[i]) : value; state.dirty = true; }];
        },
        useReducer(reducer, initial, init) {
            const i = state.cursor++;
            if (!(i in state.slots)) state.slots[i] = init ? init(initial) : initial;
            return [state.slots[i], action => { state.slots[i] = reducer(state.slots[i], action); state.dirty = true; }];
        },
        useRef(value) { const i = state.cursor++; return state.slots[i] ??= { current: value }; },
        useMemo(fn, deps) { const i = state.cursor++; if (!state.slots[i] || !same(state.slots[i].deps, deps)) state.slots[i] = { value: fn(), deps }; return state.slots[i].value; },
        useCallback(fn, deps) { const i = state.cursor++; if (!state.slots[i] || !same(state.slots[i].deps, deps)) state.slots[i] = { fn, deps }; return state.slots[i].fn; },
        useId() { const i = state.cursor++; return state.slots[i] ??= `id${i}`; },
        useEffect(fn, deps) { effect(state, fn, deps, same); },
        useLayoutEffect(fn, deps) { effect(state, fn, deps, same); },
    };
}
function effect(state, fn, deps, same) {
    const i = state.cursor++;
    if (!state.slots[i] || deps === undefined || !same(state.slots[i].deps, deps)) {
        const previous = state.slots[i];
        state.slots[i] = { deps, cleanup: previous?.cleanup };
        state.effects.push(() => { previous?.cleanup?.(); state.slots[i].cleanup = fn(); });
    }
}

/** `require` resolution: `stubs` by exact id, `../common/*` from the compiled library, else fail loudly. */
function load(relative, stubs = {}, state = { cursor: 0, slots: [], effects: [] }, globals = {}) {
    const React = createReact(state);
    const file = path.join(lib, relative), exports = {};
    const local = id => {
        if (id in stubs) return stubs[id];
        if (id === '@theia/core/shared/react') return React;
        if (id.startsWith('../common/')) return require(path.resolve(path.dirname(file), id));
        if ('*' in stubs) return stubs['*'];
        throw new Error(`Unexpected dependency of ${relative}: ${id}`);
    };
    // Same realm as the test, so results compare with deepStrictEqual; browser globals are parameters.
    const scope = { exports, require: local, requestAnimationFrame: fn => fn(), localStorage: { getItem: () => null, setItem() {} }, ...globals };
    vm.compileFunction(fs.readFileSync(file, 'utf8'), Object.keys(scope), { filename: file })(...Object.values(scope));
    return { exports, React, state };
}

const isNode = value => value && typeof value === 'object' && !Array.isArray(value) && 'type' in value && 'props' in value;
function expand(node) {
    if (Array.isArray(node)) return node.map(expand);
    if (!isNode(node)) return node;
    if (typeof node.type === 'function' && !/^class\s/.test(Function.prototype.toString.call(node.type))) return expand(node.type(node.props));
    return { ...node, props: { ...node.props, children: expand(node.props.children) } };
}
function nodes(tree) {
    const all = [];
    const walk = value => { if (Array.isArray(value)) value.forEach(walk); else if (isNode(value)) { all.push(value); walk(value.props.children); } };
    walk(tree); return all;
}
const text = node => {
    if (Array.isArray(node)) return node.map(text).join('');
    if (node === null || node === undefined || typeof node === 'boolean') return '';
    return isNode(node) ? text(node.props.children) : String(node);
};

/** Render `exports[name](props)` with hooks; `render()` re-runs it and pending effects. */
function component(relative, name, props, stubs = {}, globals = {}) {
    const state = { cursor: 0, slots: [], effects: [] };
    const { exports } = load(relative, stubs, state, globals);
    let tree, dead = false;
    const render = () => {
        if (dead) return tree;
        state.cursor = 0;
        tree = expand(exports[name](props));
        for (const run of state.effects.splice(0)) run();
        return tree;
    };
    const api = {
        exports, props, render,
        get tree() { return tree; },
        nodes: () => nodes(tree),
        text: node => text(node ?? tree),
        find: predicate => nodes(tree).find(predicate),
        all: predicate => nodes(tree).filter(predicate),
        button: label => nodes(tree).find(n => n.type === 'button' && (n.props['aria-label'] ?? text(n)).trim() === label),
        labelled: label => nodes(tree).find(n => n.props?.['aria-label'] === label),
        async flush(rounds = 6) { for (let i = 0; i < rounds; i++) { await new Promise(r => setImmediate(r)); render(); } },
        unmount() { dead = true; for (const slot of state.slots) slot?.cleanup?.(); },
    };
    return api;
}

const deferred = () => { let resolve, reject; const promise = new Promise((a, b) => { resolve = a; reject = b; }); return { promise, resolve, reject }; };

module.exports = { load, component, expand, nodes, text, deferred, lib };
