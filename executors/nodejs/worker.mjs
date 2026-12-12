import {createRequire} from 'node:module';
import {createInterface} from 'node:readline';
import {realpathSync, statSync} from 'node:fs';
import {join, relative, isAbsolute} from 'node:path';
import {pathToFileURL} from 'node:url';

async function loadDriver() {
    const root = realpathSync(process.env.PLAYBACK_DRIVER);
    const name = process.env.PLAYBACK_MODULE || 'dmdb';
    const requireDriver = createRequire(join(root, 'package.json'));
    const file = statSync(root).isFile();
    const entry = file ? root : realpathSync(requireDriver.resolve(name));
    const rel = relative(root, entry);
    if (rel.startsWith('..') || isAbsolute(rel)) {
        throw new Error('driver resolved outside configured directory');
    }

    if (!file && !entry.endsWith('.mjs')) {
        try {
            const driver = requireDriver(name);
            // A CommonJS driver can have its own unrelated 'default' property.
            if (typeof driver.getConnection === 'function') return {driver, name, entry};
        } catch (error) {
            // A .js package can be ES modules and use top-level await.
            if (!['ERR_REQUIRE_ESM', 'ERR_REQUIRE_ASYNC_MODULE'].includes(error.code)) throw error;
        }
    }
    const loaded = await import(pathToFileURL(entry).href);
    return {driver: loaded.default ?? loaded, name, entry};
}

function decodeHex(text) {
    // Buffer.from silently truncates odd or non-hex input.
    if (text.length % 2 || /[^0-9a-f]/i.test(text)) throw new Error('invalid hexadecimal field');
    return Buffer.from(text, 'hex');
}

function parameter(field) {
    if (field === 'N') return null;
    const bytes = decodeHex(field.slice(1));
    if (field.startsWith('B')) return bytes;
    if (field.startsWith('S')) return bytes.toString('utf8');
    throw new Error('invalid parameter frame');
}

function decode(line) {
    let mode;
    if (line[1] === ':') {
        mode = line[0];
        line = line.slice(2);
    }
    const [query, ...fields] = line.split('\t');
    const sql = decodeHex(query).toString('utf8');
    if (!sql || sql.includes('\0')) throw new Error('invalid SQL frame');
    return {mode, sql, parameters: fields.map(parameter)};
}

async function replay(connection) {
    let autoCommit;
    for await (const line of createInterface({input: process.stdin, crlfDelay: Infinity})) {
        const {mode, sql, parameters} = decode(line);
        if (mode === 'A' || mode === 'M') autoCommit = mode === 'A';
        if (autoCommit !== undefined) await connection.execute(sql, parameters, {autoCommit});
        else if (parameters.length) await connection.execute(sql, parameters);
        else await connection.execute(sql);
        console.log('OK');
    }
}

const {driver, name, entry} = await loadDriver();
const connection = await driver.getConnection(JSON.parse(process.env.PLAYBACK_CONNECTION));
try {
    console.log('READY', name, entry, driver.versionString ?? '');
    await replay(connection);
} finally {
    await connection.close();
}
