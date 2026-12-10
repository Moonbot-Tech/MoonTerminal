CREATE TABLE orders_rep (
    core_uid INTEGER NOT NULL,
    core_name TEXT,
    newrecid INTEGER NOT NULL,
    coin TEXT,
    buydate INTEGER,
    closedate INTEGER,
    buyprice REAL,
    sellprice REAL,
    quantity REAL,
    isshort INTEGER,
    isemulator INTEGER,
    isdeleted INTEGER
);
INSERT INTO orders_rep VALUES
    (7, 'A', 11, 'BTCUSDT', 50, 100, 10.0, 12.0, 2.0, 0, 0, 0),
    (7, 'A', 12, 'BTCUSDT', 100, 200, 20.0, 18.0, 3.0, 1, 0, 0),
    (8, 'B', 13, 'BTCUSDT', 110, 150, 30.0, 31.0, 4.0, 0, 0, 0),
    (7, 'A', 14, 'BTCUSDT-PERP', 120, 160, 40.0, 41.0, 5.0, 0, 0, 0),
    (7, 'A', 15, 'BTCUSDT', 130, 201, 50.0, 51.0, 6.0, 0, 0, 0);
