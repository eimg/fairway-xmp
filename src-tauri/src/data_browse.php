<?php
// Refresh the catalog and selected table with a single worker launch. The
// catalog and SQL editor must remain available even if a table cannot load.
function browse($db, $r) {
    $names = run_request($db, ['op'=>'databases'] + $r)['databases'];
    $database = in_array($r['database'] ?? '', $names, true) ? $r['database'] : ($names[0] ?? '');
    $r['database'] = $database;
    $tables = $database === '' ? [] : run_request($db, ['op'=>'tables'] + $r)['tables'];
    $table = in_array($r['table'] ?? '', array_column($tables,'name'), true) ? $r['table'] : ($tables[0]['name'] ?? '');
    $result = ['databases'=>$names, 'database'=>$database, 'tables'=>$tables, 'table'=>$table];
    if ($table === '') return $result;
    $r['table'] = $table;
    foreach (['rows'=>'page', 'structure'=>'structure'] as $op=>$field) {
        try {
            $result[$field] = run_request($db, ['op'=>$op] + $r);
        } catch (Throwable $e) {
            $result[$field.'Error'] = $e->getMessage();
        }
    }
    return $result;
}
