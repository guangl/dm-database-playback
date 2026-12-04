const {DatabaseSync} = require('node:sqlite');
exports.getConnection = async () => {
    const db = new DatabaseSync(':memory:');
    return {execute(sql) { db.exec(sql); }, close() { db.close(); }};
};
