<?php
// One native request. MySQL restricts data reads to the selected project. Only these fixed read operations can be batched.
function browse($db, $r, $project = null) {
    $result = [];
    if (empty($r['tableOnly'])) {
        $names = run_request($db, ['op'=>'databases'] + $r)['databases'];
        $database = in_array($r['database'] ?? '', $names, true) ? $r['database'] : ($names[0] ?? '');
        $r['database'] = $database;
        $tables = $database === '' ? [] : run_request($db, ['op'=>'tables'] + $r)['tables'];
        $r['table'] = in_array($r['table'] ?? '', array_column($tables,'name'), true) ? $r['table'] : ($tables[0]['name'] ?? '');
        $result = ['databases'=>$names,'database'=>$database,'tables'=>$tables];
    }
    $r['table'] ??= '';
    $result['table'] = $r['table'];
    if ($r['table'] !== '') {
        foreach (['rows'=>'page', 'structure'=>'structure'] as $op=>$field) {
            try {
                $reader = $project && $op === 'rows' ? $project($r['database']) : $db;
                $result[$field] = run_request($reader, ['op'=>$op] + $r);
            }
            catch (Throwable $e) { $result[$field.'Error'] = $e->getMessage(); }
        }
    }
    return $result;
}
