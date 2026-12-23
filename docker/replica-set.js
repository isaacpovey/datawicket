rs.initiate({ _id: "rs0", members: [{ _id: 0, host: "localhost:27017" }] });
while (!db.hello().isWritablePrimary) sleep(100);
