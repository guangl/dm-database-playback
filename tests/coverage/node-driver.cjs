const {DatabaseSync} = require('node:sqlite');

exports.versionString = `node:sqlite ${process.versions.sqlite}`;
exports.getConnection = async () => {
    const db = new DatabaseSync(':memory:');
    // Older node:sqlite releases lack isTransaction. Track transactions
    // started by this fixture until a successful completion statement.
    let started = false;
    return {
        execute(sql, params, options) {
            const completion = /^(commit|rollback)\s*;?$/i.test(sql.trim());
            if (options && !options.autoCommit && !(db.isTransaction ?? started) && !completion) {
                db.exec('begin');
                started = true;
            }
            if (params?.length) db.prepare(sql).run(...params);
            else db.exec(sql);
            if (completion) started = false;
        },
        close() { db.close(); }
    };
};
