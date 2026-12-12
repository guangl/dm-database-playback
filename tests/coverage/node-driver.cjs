const {DatabaseSync} = require('node:sqlite');

exports.versionString = `node:sqlite ${process.versions.sqlite}`;
exports.getConnection = async ({database = ':memory:'}) => {
    const db = new DatabaseSync(database);
    // Track the transactions opened by the adapter on older node:sqlite versions.
    let pending = false;
    return {
        execute(sql, params, options) {
            if (options) {
                const finish = /^(commit|rollback)\s*;?$/i.test(sql.trim());
                if (pending && (finish || options.autoCommit)) {
                    db.exec(finish ? sql : 'commit');
                    pending = false;
                }
                if (finish) return;
                if (!options.autoCommit && !pending) {
                    db.exec('begin');
                    pending = true;
                }
            }
            if (params?.length) db.prepare(sql).run(...params);
            else db.exec(sql);
        },
        close() { db.close(); }
    };
};
