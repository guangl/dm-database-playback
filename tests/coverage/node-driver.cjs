const {DatabaseSync} = require('node:sqlite');

exports.versionString = `node:sqlite ${process.versions.sqlite}`;
exports.getConnection = async () => {
    const db = new DatabaseSync(':memory:');
    return {
        execute(sql, params) {
            if (params) db.prepare(sql).run(...params);
            else db.exec(sql);
        },
        close() { db.close(); }
    };
};
