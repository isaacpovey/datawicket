#!/bin/bash
# The image has no folder for scripts that run at the first start.
set -euo pipefail

rm -f /tmp/seeded
/opt/mssql/bin/sqlservr &
server=$!
trap 'kill -TERM $server' TERM INT

sql() {
    SQLCMDPASSWORD=$MSSQL_SA_PASSWORD /opt/mssql-tools18/bin/sqlcmd -C -b -U sa "$@"
}

until sql -Q "select 1" >/dev/null 2>&1; do
    kill -0 $server
    sleep 1
done
exists=$(sql -h -1 -W -Q "set nocount on; select count(*) from sys.databases where name = 'shop'")
if [[ $exists == 0 ]]; then
    # It gets the name "shop" last, so half of one never passes for all of it.
    sql -i /seed/shop.sql
fi
touch /tmp/seeded
wait $server
