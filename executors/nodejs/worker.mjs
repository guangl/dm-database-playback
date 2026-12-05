import {createRequire} from 'node:module';
import {createInterface} from 'node:readline';
import {realpathSync, statSync} from 'node:fs';
import {join, relative, isAbsolute} from 'node:path';
import {pathToFileURL} from 'node:url';

const root = realpathSync(process.env.PLAYBACK_DRIVER);
const requireDriver = createRequire(join(root, 'package.json'));
const name = process.env.PLAYBACK_MODULE || 'dmdb';
const entry = statSync(root).isFile() ? root : realpathSync(requireDriver.resolve(name));
const rel = relative(root, entry);
if (rel.startsWith('..') || isAbsolute(rel)) throw new Error('driver resolved outside configured directory');
const loaded = await import(pathToFileURL(entry).href);
const driver = loaded.default ?? loaded;
const connection = await driver.getConnection(JSON.parse(process.env.PLAYBACK_CONNECTION));
try {
    console.log('READY', name, entry, driver.versionString ?? '');
    let autoCommit;
    for await (let line of createInterface({input:process.stdin, crlfDelay:Infinity})) {
        if (line[1] === ':') {
            if (line[0] === 'A' || line[0] === 'M') autoCommit = line[0] === 'A';
            line = line.slice(2);
        }
        const [query, ...fields] = line.split('\t');
        const sql = Buffer.from(query, 'hex').toString('utf8');
        const parameters = fields.map(field => {
            if (field === 'N') return null;
            const bytes = Buffer.from(field.slice(1), 'hex');
            if (field.startsWith('B')) return bytes;
            if (field.startsWith('S')) return bytes.toString('utf8');
            throw new Error('invalid parameter frame');
        });
        if (autoCommit !== undefined) await connection.execute(sql, parameters, {autoCommit});
        else if (parameters.length) await connection.execute(sql, parameters);
        else await connection.execute(sql);
        console.log('OK');
    }
} finally {
    await connection.close();
}
