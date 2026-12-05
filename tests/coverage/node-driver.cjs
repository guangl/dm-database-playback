const {DatabaseSync} = require('node:sqlite');

exports.versionString = `node:sqlite ${process.versions.sqlite}`;
exports.getConnection = async () => {
    const db = new DatabaseSync(':memory:');
    return {
        execute(sql, params, options) {
            if (options && !options.autoCommit && !db.isTransaction && !/^(commit|rollback)$/i.test(sql)) db.exec('begin');
            if (params?.length) db.prepare(sql).run(...params);
            else db.exec(sql);
        },
        close() { db.close(); }
    };
};
