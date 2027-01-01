<?php
require_once __DIR__ . '/data_browse.php';
// Private stdin/stdout worker, executed only by Fairway's Rust backend.
// Database values stay strings so BIGINT/DECIMAL values survive JavaScript intact.
function ident($value) {
    if (!is_string($value) || $value === '' || preg_match_all('/./us', $value) > 64 || preg_match('/\p{Cc}/u', $value)) throw new Exception('Use a name of 1–64 characters without control characters.');
    return '`' . str_replace('`', '``', $value) . '`';
}
function user_db($name) {
    ident($name);
    if (in_array(strtolower($name), ['mysql','information_schema','performance_schema','sys'], true)) throw new Exception('System databases are not managed by the data browser.');
    return $name;
}
// Use an installation-specific identity per schema. The administrative connection
// is never handed to user SQL. The password is stable across restarts and stays
// out of the command line, logs, exported project recipes and diagnostics.
function project_account($admin, $name, $secret) {
    $db = user_db($name);
    $actual = rows($admin, 'SELECT SCHEMA_NAME AS db FROM information_schema.SCHEMATA WHERE SCHEMA_NAME=?', [$db]);
    if (count($actual)!==1 || strcasecmp($actual[0]['db'],$db)!==0) throw new Exception('Refresh the database list before connecting.');
    $db = user_db($actual[0]['db']);
    $user = 'fw_'.substr(hash_hmac('sha256',"account\0".$db,$secret),0,24);
    $password = hash_hmac('sha256',"password\0".$db,$secret);
    $partial = (int)$admin->query('SELECT @@global.partial_revokes')->fetchColumn();
    // Database-level GRANT interprets % and _ as wildcards unless partial_revokes is enabled.
    $schema = $partial ? $db : strtr($db,['\\'=>'\\\\','%'=>'\\%','_'=>'\\_']);
    $schema = '`'.str_replace('`','``',$schema).'`';
    $hosts = rows($admin,'SELECT Host FROM mysql.user WHERE User=?',[$user]);
    foreach (['127.0.0.1','localhost'] as $host) {
        if (in_array($host,array_column($hosts,'Host'),true)) continue;
        $account = "'$user'@'$host'";
        try {
            $admin->exec("CREATE USER $account IDENTIFIED BY '$password'");
            try { $admin->exec("GRANT ALL PRIVILEGES ON $schema.* TO $account"); }
            catch (Throwable $error) { $admin->exec("DROP USER $account"); throw $error; }
        } catch (Throwable $error) { throw new Exception('Could not provision the project account. Check the database name and server policy.'); }
    }
    return ['user'=>$user,'password'=>$password,'database'=>$db];
}
function teaching_access($admin,$retire) {
    $legacy = false;
    foreach (['127.0.0.1','localhost'] as $host) {
        $account = "'fairway'@'$host'";
        if (!rows($admin,"SELECT 1 FROM mysql.user WHERE User='fairway' AND Host=?",[$host])) continue;
        foreach ($admin->query("SHOW GRANTS FOR $account")->fetchAll(PDO::FETCH_COLUMN) as $grant) {
            if (!str_starts_with($grant,'GRANT USAGE ON') && str_contains($grant,' ON *.* TO ')) {
                if (!$retire) { $legacy=true; break; }
                $admin->exec("GRANT ALL PRIVILEGES ON `fairway`.* TO $account");
                $admin->exec("REVOKE ALL PRIVILEGES ON *.* FROM $account");
                break;
            }
        }
    }
    return ['legacy'=>$legacy,'message'=>$retire?'Global teaching grants removed. Reconnect existing clients.':'Checked teaching grants.'];
}
function rows($db, $sql, $args = []) { $s = $db->prepare($sql); $s->execute($args); return $s->fetchAll(PDO::FETCH_ASSOC); }
function table_columns($db, $schema, $table) {
    $result = rows($db, 'SELECT COLUMN_NAME AS name, COLUMN_TYPE AS type, IS_NULLABLE AS nullable, COLUMN_DEFAULT AS defaultValue, EXTRA AS extra, COLUMN_KEY AS columnKey, GENERATION_EXPRESSION AS expression, COLLATION_NAME AS collation, COLUMN_COMMENT AS comment FROM information_schema.COLUMNS WHERE TABLE_SCHEMA=? AND TABLE_NAME=? ORDER BY ORDINAL_POSITION', [$schema,$table]);
    if (!$result) throw new Exception('This table no longer exists. Refresh the database.');
    foreach ($result as &$c) { $c['nullable'] = $c['nullable'] === 'YES'; $c['binary'] = (bool)preg_match('/^(binary|varbinary|.*blob|bit|geometry|point|linestring|polygon|multipoint|multilinestring|multipolygon|geometrycollection)\b/i', $c['type']); $c['generated'] = $c['expression'] !== ''; }
    return $result;
}
function table_kind($db, $schema, $table) {
    $r = rows($db, 'SELECT TABLE_TYPE AS kind FROM information_schema.TABLES WHERE TABLE_SCHEMA=? AND TABLE_NAME=?', [$schema,$table]);
    if (!$r) throw new Exception('This table no longer exists.');
    return $r[0]['kind'];
}
function stable_key($db, $schema, $table, $columns) {
    if (table_kind($db,$schema,$table) !== 'BASE TABLE') return [];
    $indexes = rows($db, 'SELECT INDEX_NAME AS name, COLUMN_NAME AS col, SUB_PART AS prefix FROM information_schema.STATISTICS WHERE TABLE_SCHEMA=? AND TABLE_NAME=? AND NON_UNIQUE=0 AND IS_VISIBLE=\'YES\' ORDER BY (INDEX_NAME=\'PRIMARY\') DESC, INDEX_NAME, SEQ_IN_INDEX', [$schema,$table]);
    $groups = []; foreach ($indexes as $index) $groups[$index['name']][] = $index;
    $map = array_column($columns, null, 'name');
    foreach ($groups as $parts) {
        $key = []; foreach ($parts as $part) {
            $column = $map[$part['col']] ?? null;
            if (!$column || $column['nullable'] || $column['binary'] || $part['prefix'] !== null) { $key = []; break; }
            $key[] = $part['col'];
        }
        if ($key) return $key;
    }
    return [];
}
// Keep representation and concurrency separate: text is converted to UTF-8 for
// display, while fingerprints are computed by MySQL over every complete value.
function display_value($c) {
    $q=ident($c['name']);
    if (preg_match('/^bit\((\d+)\)/i',$c['type'],$bits)) return "CONCAT('0x',LPAD(HEX($q)," . (int)(ceil((int)$bits[1]/8)*2) . ",'0'))";
    // MySQL formats FLOAT to only six significant digits. Widening its exact
    // stored binary value first also makes FLOAT key values round-trip.
    if (preg_match('/^float\b/i',$c['type'])) $q="CAST($q AS DOUBLE)";
    return $c['binary'] ? "CONCAT('0x',HEX($q))" : "CAST($q AS CHAR CHARACTER SET utf8mb4)";
}
function row_version($schema,$table,$columns,$key) {
    $parts=["'" . hash('sha256',json_encode([$schema,$table,$columns,$key],JSON_THROW_ON_ERROR)) . "'"];
    foreach ($columns as $c) { $q=ident($c['name']); if (preg_match('/^float\b/i',$c['type'])) $q="CAST($q AS DOUBLE)"; $parts[]="IF($q IS NULL,'N',CONCAT('V',SHA2(CAST($q AS BINARY),256)))"; }
    return 'SHA2(CONCAT(' . implode(',',$parts) . '),256)';
}
function row_locator($key,$r,$readOnly=false) {
    $ref=$r['rowRef']??null;
    if ($ref!==null && (!is_array($ref) || !preg_match('/^[a-f0-9]{64}$/D',$ref['version']??'') || !is_array($ref['key']??null))) throw new Exception('Refresh this row before changing it.');
    if (!$key) { if ($readOnly && $ref!==null) return ['',[]]; throw new Exception('This table has no non-null primary or unique key. Use SQL for ambiguous edits.'); }
    $identity=$ref===null?($r['original']??[]):$ref['key'];
    if (!is_array($identity) || ($ref!==null && count($identity)!==count($key))) throw new Exception('Refresh this row before changing it.');
    $where=[]; $args=[];
    foreach ($key as $name) {
        if (!isset($identity[$name]) || !is_string($identity[$name])) throw new Exception('Refresh this row before changing it.');
        $where[]=ident($name).'=?'; $args[]=$identity[$name];
    }
    return [implode(' AND ',$where),$args];
}
function foreign_keys($db, $schema, $table) {
    $raw = rows($db, 'SELECT k.CONSTRAINT_NAME AS name, k.TABLE_SCHEMA AS db, k.TABLE_NAME AS tbl, k.COLUMN_NAME AS col, k.REFERENCED_TABLE_SCHEMA AS refDb, k.REFERENCED_TABLE_NAME AS refTable, k.REFERENCED_COLUMN_NAME AS refCol, r.UPDATE_RULE AS onUpdate, r.DELETE_RULE AS onDelete FROM information_schema.KEY_COLUMN_USAGE k JOIN information_schema.REFERENTIAL_CONSTRAINTS r ON r.CONSTRAINT_SCHEMA=k.CONSTRAINT_SCHEMA AND r.TABLE_NAME=k.TABLE_NAME AND r.CONSTRAINT_NAME=k.CONSTRAINT_NAME WHERE (k.TABLE_SCHEMA=? AND k.TABLE_NAME=?) OR (k.REFERENCED_TABLE_SCHEMA=? AND k.REFERENCED_TABLE_NAME=?) ORDER BY k.TABLE_SCHEMA,k.TABLE_NAME,k.CONSTRAINT_NAME,k.ORDINAL_POSITION', [$schema,$table,$schema,$table]);
    $groups = [];
    foreach ($raw as $part) {
        $id = json_encode([$part['db'],$part['tbl'],$part['name']]);
        if (!isset($groups[$id])) $groups[$id] = ['name'=>$part['name'],'database'=>$part['db'],'table'=>$part['tbl'],'columns'=>[],'referencedDatabase'=>$part['refDb'],'referencedTable'=>$part['refTable'],'referencedColumns'=>[],'onUpdate'=>$part['onUpdate'],'onDelete'=>$part['onDelete']];
        $groups[$id]['columns'][] = $part['col']; $groups[$id]['referencedColumns'][] = $part['refCol'];
    }
    return ['foreignKeys'=>array_values(array_filter($groups,fn($fk)=>$fk['database']===$schema && $fk['table']===$table)), 'referencedBy'=>array_values(array_filter($groups,fn($fk)=>$fk['referencedDatabase']===$schema && $fk['referencedTable']===$table))];
}
function table_indexes($db, $schema, $table, $links, $columns) {
    $raw = rows($db, 'SELECT INDEX_NAME AS name, NON_UNIQUE AS nonUnique, COLUMN_NAME AS col, EXPRESSION AS expr, COLLATION AS direction, SUB_PART AS prefix, INDEX_TYPE AS type, IS_VISIBLE AS visible, INDEX_COMMENT AS comment FROM information_schema.STATISTICS WHERE TABLE_SCHEMA=? AND TABLE_NAME=? ORDER BY (INDEX_NAME=\'PRIMARY\') DESC,INDEX_NAME,SEQ_IN_INDEX', [$schema,$table]);
    $groups = [];
    foreach ($raw as $part) {
        $name = $part['name'];
        if (!isset($groups[$name])) $groups[$name] = ['name'=>$name,'unique'=>!(int)$part['nonUnique'],'primary'=>$name==='PRIMARY','type'=>$part['type'],'parts'=>[],'details'=>implode(' · ',array_filter([$part['visible']==='NO'?'Invisible':'',$part['comment']])),'sql'=>null,'removable'=>true,'reason'=>''];
        $groups[$name]['parts'][] = ['name'=>$part['col'],'expression'=>$part['expr'],'direction'=>$part['direction']==='D'?'DESC':'ASC','prefix'=>$part['prefix'],'collation'=>null];
        if ($part['expr'] !== null || $part['prefix'] !== null || $part['type'] !== 'BTREE' || $part['visible'] !== 'YES') $groups[$name]['reason'] = 'Advanced index; manage it in SQL.';
    }
    foreach ($groups as &$index) {
        if ($index['primary']) $index['reason'] = 'Primary key; manage it in SQL.';
        $names = array_map(fn($part)=>strtolower($part['name'] ?? ''),$index['parts']);
        foreach ($columns as $c) if (stripos($c['extra'],'auto_increment')!==false && ($names[0]??null)===strtolower($c['name'])) $index['reason'] = 'Supports an automatic ID; manage it in SQL.';
        foreach ([[$links['foreignKeys'],'columns'],[$links['referencedBy'],'referencedColumns']] as [$keys,$field]) foreach ($keys as $fk) if (array_slice($names,0,count($fk[$field]))===array_map('strtolower',$fk[$field])) $index['reason'] = 'Supports a foreign key; manage it in SQL.';
        $index['removable'] = $index['reason']==='';
    }
    unset($index); return array_values($groups);
}
function create_index($db, $schema, $table, $r, $map) {
    $name = $r['name'] ?? ''; $qn = ident($name);
    if (strcasecmp($name,'PRIMARY')===0) throw new Exception('Primary keys are managed separately.');
    $parts = $r['indexColumns'] ?? [];
    if (!is_array($parts) || count($parts)<1 || count($parts)>16) throw new Exception('Choose 1–16 index columns in order.');
    $seen=[]; foreach ($parts as $part) {
        if (!is_string($part) || !isset($map[$part]) || in_array(strtolower($part),$seen,true)) throw new Exception('Choose existing, distinct index columns.');
        if ($map[$part]['generated'] || $map[$part]['binary'] || preg_match('/^(.*text|json)\b/i',$map[$part]['type'])) throw new Exception('Use SQL for indexes on text, JSON, binary or generated columns.');
        $seen[]=strtolower($part);
    }
    try { $db->exec('CREATE ' . (($r['unique'] ?? false) === true ? 'UNIQUE ' : '') . "INDEX $qn ON " . ident($table) . ' (' . implode(',',array_map('ident',$parts)) . ')'); }
    catch (PDOException $e) { if (($r['unique'] ?? false) === true && (int)($e->errorInfo[1] ?? 0)===1062) throw new Exception('Cannot create this unique index because existing values contain duplicates. No index was created.'); throw $e; }
    return ['message'=>($r['unique'] ?? false) === true ? 'Unique index created.' : 'Index created.'];
}
function index_snapshot($value) {
    // Native JSON maps reorder object keys; preserve values and ordered list positions.
    if (is_array($value)) { ksort($value); foreach ($value as &$part) $part=index_snapshot($part); unset($part); }
    return $value;
}
function column_sql($db, $c) {
    $type = strtoupper($c['type'] ?? '');
    $types = ['INT','BIGINT','SMALLINT','TINYINT','DECIMAL','FLOAT','DOUBLE','CHAR','VARCHAR','TEXT','LONGTEXT','BOOLEAN','DATE','DATETIME','TIMESTAMP','JSON','BLOB'];
    if (!in_array($type,$types,true)) throw new Exception('Choose a supported column type.');
    $sql = ident($c['name'] ?? '') . ' ' . $type;
    if (in_array($type,['CHAR','VARCHAR'],true)) {
        $length = filter_var($c['length'] ?? null,FILTER_VALIDATE_INT);
        if (!$length || $length < 1 || $length > ($type === 'CHAR' ? 255 : 16383)) throw new Exception('Enter a valid character length.');
        $sql .= "($length)";
    }
    if ($type === 'DECIMAL') {
        $p = filter_var($c['length'] ?? 10,FILTER_VALIDATE_INT); $s = filter_var($c['scale'] ?? 2,FILTER_VALIDATE_INT);
        if ($p === false || $s === false || $p < 1 || $p > 65 || $s < 0 || $s > min(30,$p)) throw new Exception('Choose DECIMAL precision 1–65 and a valid scale.');
        $sql .= "($p,$s)";
    }
    if (!empty($c['unsigned']) && in_array($type,['INT','BIGINT','SMALLINT','TINYINT','DECIMAL','FLOAT','DOUBLE'],true)) $sql .= ' UNSIGNED';
    $nullable = !empty($c['nullable']) && empty($c['primary']) && empty($c['autoIncrement']);
    $sql .= $nullable ? ' NULL' : ' NOT NULL';
    $mode = $c['defaultMode'] ?? 'none';
    if ($mode === 'null') { if (!$nullable) throw new Exception('A NOT NULL column cannot default to NULL.'); $sql .= ' DEFAULT NULL'; }
    elseif ($mode === 'value') { $literal=$db->quote((string)($c['defaultValue'] ?? '')); $sql.=' DEFAULT ' . (in_array($type,['TEXT','LONGTEXT','JSON','BLOB'],true) ? "($literal)" : $literal); }
    elseif ($mode === 'current_timestamp') {
        if (!in_array($type,['TIMESTAMP','DATETIME'],true)) throw new Exception('CURRENT_TIMESTAMP is available for timestamp and datetime columns.');
        $sql .= ' DEFAULT CURRENT_TIMESTAMP';
    } elseif ($mode !== 'none') throw new Exception('Unsupported default value.');
    if (!empty($c['autoIncrement'])) {
        if (!in_array($type,['INT','BIGINT','SMALLINT','TINYINT'],true) || empty($c['primary']) || $mode !== 'none') throw new Exception('Auto-increment needs an integer primary key without a default.');
        $sql .= ' AUTO_INCREMENT';
    }
    return $sql;
}
function result_set($s, $limit = 200) {
    $columns = []; for ($i=0;$i<$s->columnCount();$i++) $columns[] = $s->getColumnMeta($i)['name'];
    $data = []; $truncated = false;
    if ($columns) while (($row = $s->fetch(PDO::FETCH_NUM)) !== false) {
        if (count($data) >= $limit) { $truncated = true; break; }
        foreach ($row as &$v) if ($v !== null && !preg_match('//u',(string)$v)) $v = '0x' . bin2hex($v);
        unset($v); $data[] = $row;
    }
    // Unbuffered MySQL refuses the next result while any row is still unread.
    if ($truncated) while ($s->fetch(PDO::FETCH_NUM) !== false) {}
    return ['columns'=>$columns,'rows'=>$data,'affected'=>$s->rowCount(),'truncated'=>$truncated];
}
function run_request($db, $r) {
    $op = $r['op'] ?? '';
    if ($op === 'databases') return ['databases'=>array_column(rows($db,"SELECT SCHEMA_NAME AS name FROM information_schema.SCHEMATA WHERE SCHEMA_NAME NOT IN ('mysql','sys','information_schema','performance_schema') ORDER BY SCHEMA_NAME"),'name')];
    $schema = user_db($r['database'] ?? ''); $qdb = ident($schema);
    if ($op === 'create_database') { $db->exec("CREATE DATABASE $qdb CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci"); return ['message'=>'Database created.']; }
    if ($op === 'drop_database') { $db->exec("DROP DATABASE $qdb"); return ['message'=>'Database deleted. A SQL backup was saved first.']; }
    if ($op === 'rename_database') {
        // MySQL has no atomic schema rename. Do not guess at migrating objects or application references.
        $name = user_db($r['name'] ?? '');
        $original = rows($db,'SELECT DEFAULT_CHARACTER_SET_NAME AS charset, DEFAULT_COLLATION_NAME AS collation FROM information_schema.SCHEMATA WHERE SCHEMA_NAME=?',[$schema]);
        if (!$original) throw new Exception('The database no longer exists. Refresh the database list.');
        $objects = rows($db,'SELECT (SELECT COUNT(*) FROM information_schema.TABLES WHERE TABLE_SCHEMA=?) + (SELECT COUNT(*) FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA=?) + (SELECT COUNT(*) FROM information_schema.EVENTS WHERE EVENT_SCHEMA=?) AS n',[$schema,$schema,$schema]);
        if ((int)$objects[0]['n'] !== 0) throw new Exception('Only empty databases can be renamed in this first version. For populated databases, export SQL and import it into a new database; the original is preserved.');
        $charset=$original[0]['charset']; $collation=$original[0]['collation'];
        if (!preg_match('/^[a-zA-Z0-9_]+$/',$charset . $collation)) throw new Exception('Use SQL to preserve this database character set.');
        $db->exec('CREATE DATABASE ' . ident($name) . " CHARACTER SET $charset COLLATE $collation");
        // Preserve the original schema if anything appeared concurrently rather than drop new work.
        $check = rows($db,'SELECT (SELECT COUNT(*) FROM information_schema.TABLES WHERE TABLE_SCHEMA=?) + (SELECT COUNT(*) FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA=?) + (SELECT COUNT(*) FROM information_schema.EVENTS WHERE EVENT_SCHEMA=?) AS n',[$schema,$schema,$schema]);
        if ((int)$check[0]['n'] !== 0) throw new Exception('The database changed during rename. Both databases were preserved.');
        $db->exec("DROP DATABASE $qdb"); return ['message'=>'Database renamed. Update project connection settings.'];
    }
    $db->exec("USE $qdb");
    if ($op === 'tables') return ['tables'=>rows($db,'SELECT TABLE_NAME AS name, TABLE_TYPE AS kind FROM information_schema.TABLES WHERE TABLE_SCHEMA=? ORDER BY TABLE_NAME',[$schema])];
    if ($op === 'query') {
        $sql = trim($r['sql'] ?? ''); if ($sql === '' || strlen($sql)>1024*1024) throw new Exception('Enter SQL up to 1 MiB.');
        $db->exec('SET SESSION sql_select_limit=201');
        // Native prepared statements cannot contain a multi-statement SQL script.
        // Form actions still use native bound parameters on their own connections.
        $db->setAttribute(PDO::ATTR_EMULATE_PREPARES,true);
        $db->setAttribute(PDO::MYSQL_ATTR_USE_BUFFERED_QUERY,false);
        try {
            $s = $db->query($sql); $sets=[]; $resultsTruncated=false;
            // This is a display cap, not an execution limit. Drain every result
            // so later errors and COMMIT/ROLLBACK are observed before success.
            do {
                if (count($sets)<10) $sets[]=result_set($s);
                else {
                    $resultsTruncated=true;
                    if ($s->columnCount()) while ($s->fetch(PDO::FETCH_NUM) !== false) {}
                }
            } while ($s->nextRowset());
            $s->closeCursor();
            if ($db->inTransaction()) throw new Exception('Finish the transaction with COMMIT or ROLLBACK in the same run.');
        } catch (Throwable $e) {
            // An errored multi-statement cursor can still own unread results.
            // Close it before issuing rollback; preserve the original error.
            if (isset($s)) { try { $s->closeCursor(); } catch (Throwable $ignored) {} }
            $open=$db->inTransaction();
            if ($open) $db->rollBack();
            throw new Exception($e->getMessage() . ($open ? ' Unfinished work in this run was rolled back.' : '') . ' Earlier committed statements may have completed. Refresh to check the current data.');
        }
        return ['sets'=>$sets,'resultsTruncated'=>$resultsTruncated,'message'=>$resultsTruncated?'Query completed. All statements ran; only the first ten result sets are shown.':'Query completed.'];
    }
    $table = $r['table'] ?? ''; $qt = ident($table);
    if ($op === 'create_table') {
        $defs=[]; $primary=[]; $names=[]; $auto=0;
        $columns=$r['columns'] ?? []; if (!is_array($columns) || count($columns)<1 || count($columns)>100) throw new Exception('Create a table with 1–100 columns.');
        foreach ($columns as $c) { if (in_array(strtolower($c['name'] ?? ''),$names,true)) throw new Exception('Column names must be unique.'); $names[]=strtolower($c['name']); $defs[]=column_sql($db,$c); if (!empty($c['primary'])) $primary[]=ident($c['name']); if (!empty($c['autoIncrement'])) $auto++; }
        if ($auto>1) throw new Exception('Only one column can auto-increment.');
        if ($primary) $defs[]='PRIMARY KEY (' . implode(',',$primary) . ')';
        $db->exec("CREATE TABLE $qt (" . implode(',',$defs) . ')'); return ['message'=>'Table created.'];
    }
    $columns=table_columns($db,$schema,$table); $map=array_column($columns,null,'name');
    $key=stable_key($db,$schema,$table,$columns); $kind=table_kind($db,$schema,$table);
    if ($op === 'structure') { $ddl=rows($db,"SHOW CREATE TABLE $qt"); $links=foreign_keys($db,$schema,$table); return array_merge(['columns'=>$columns,'key'=>$key,'kind'=>$kind,'sql'=>array_values($ddl[0])[1],'indexes'=>table_indexes($db,$schema,$table,$links,$columns)],$links); }
    if ($op === 'rows') {
        $where=''; $args=[];
        if (($r['filterColumn'] ?? '') !== '' && ($r['filterValue'] ?? '') !== '') {
            if (!isset($map[$r['filterColumn']])) throw new Exception('Choose a valid filter column.');
            $where=' WHERE CAST(' . ident($r['filterColumn']) . ' AS CHAR) LIKE ?'; $args[]='%' . strtr($r['filterValue'],['!'=>'!!','%'=>'!%','_'=>'!_']) . '%'; $where .= " ESCAPE '!'";
        }
        $sort=$r['sort'] ?? ($key[0] ?? $columns[0]['name']); if (!isset($map[$sort])) throw new Exception('Choose a valid sort column.');
        $direction=($r['direction'] ?? 'ASC') === 'DESC' ? 'DESC' : 'ASC';
        $offset=max(0,min(10000000,(int)($r['offset'] ?? 0))); $limit=max(1,min(100,(int)($r['limit'] ?? 50)));
        $total=empty($r['deferCount']) || $where!=='' ? rows($db,"SELECT COUNT(*) AS n FROM $qt$where",$args)[0]['n'] : null;
        // A page has at most 8K characters of previews per row, regardless of
        // table width. SQL does the slicing; PDO never buffers full large cells.
        $preview=max(1,min(1024,(int)floor(8192/count($columns))));
        $nameBytes=0; foreach ($columns as $c) $nameBytes+=strlen(json_encode($c['name']));
        $rowBudget=count($columns)*$preview*6+$nameBytes*2+count($columns)*64+32768;
        $limit=max(1,min($limit,(int)floor(max(1,6*1024*1024-strlen(json_encode($columns))*2)/$rowBudget)));
        $select=[]; foreach ($columns as $c) { $value=display_value($c); $select[]="SUBSTRING($value,1,$preview)"; $select[]="CHAR_LENGTH($value)"; }
        $select[]=row_version($schema,$table,$columns,$key);
        foreach ($key as $name) $select[]=display_value($map[$name]);
        $order=ident($sort) . " $direction"; foreach ($key as $part) if ($part!==$sort) $order.=',' . ident($part) . " $direction";
        if (!$where && $key===[$sort] && is_string($r['after']??null) && preg_match('/^(tinyint|smallint|mediumint|int|bigint)\b/i',$map[$sort]['type'])) {
            $where=' WHERE '.ident($sort).($direction==='ASC'?' > ?':' < ?');
            $args=[$r['after']]; $skip=0;
        } else $skip=$offset;
        $fetch=$limit+1; $more=false;
        $s=$db->prepare('SELECT ' . implode(',',$select) . " FROM $qt$where ORDER BY $order LIMIT $fetch OFFSET $skip"); $s->execute($args);
        $data=[]; $references=[]; $truncated=[];
        while (($raw=$s->fetch(PDO::FETCH_NUM))!==false) {
            if (count($data)===$limit) { $more=true; break; }
            $item=[]; $large=[];
            foreach ($columns as $i=>$c) { $item[$c['name']]=$raw[$i*2]; if ((int)$raw[$i*2+1]>$preview) $large[$c['name']]=['length'=>(int)$raw[$i*2+1]]; }
            $identity=[]; foreach ($key as $i=>$name) $identity[$name]=$raw[count($columns)*2+1+$i];
            $data[]=$item; $references[]=['key'=>(object)$identity,'version'=>$raw[count($columns)*2]]; $truncated[]=(object)$large;
        }
        if (!$data && $offset && $total===null) $total=$db->query("SELECT COUNT(*) FROM $qt")->fetchColumn();
        if ($total===null && !$more) $total=$offset+count($data);
        return ['columns'=>$columns,'key'=>$key,'kind'=>$kind,'rows'=>$data,'rowRefs'=>$references,'truncated'=>$truncated,'total'=>$total===null?null:(string)$total,'hasMore'=>$more,'offset'=>$offset,'limit'=>$limit];
    }
    if ($op==='cell') {
        $column=$r['column']??''; if (!isset($map[$column]) || !isset($r['rowRef'])) throw new Exception('Refresh this row before reading its value.');
        [$where,$args]=row_locator($key,$r,true); $version=row_version($schema,$table,$columns,$key);
        $where=($where!==''?$where.' AND ':'')."$version=?"; $args[]=$r['rowRef']['version'];
        $offset=max(0,min(4294967295,(int)($r['offset']??0))); $length=131072;
        $value=display_value($map[$column]);
        $found=rows($db,"SELECT SUBSTRING($value," . ($offset+1) . ",$length) AS value, CHAR_LENGTH($value) AS total FROM $qt WHERE $where LIMIT 1",$args);
        if (!$found) throw new Exception('This row changed or was deleted. Refresh before reading its value.');
        $total=(int)$found[0]['total'];
        return ['value'=>$found[0]['value'],'offset'=>$offset,'nextOffset'=>min($total,$offset+$length),'total'=>$total,'complete'=>$offset+$length>=$total];
    }
    if ($kind !== 'BASE TABLE') throw new Exception('Views are read-only in the data browser. Use the query editor for advanced changes.');
    if ($op === 'create_index') return create_index($db,$schema,$table,$r,$map);
    if ($op === 'drop_index') {
        if (($r['confirmed'] ?? false)!==true) throw new Exception('Confirm index removal first.');
        $indexes=table_indexes($db,$schema,$table,foreign_keys($db,$schema,$table),$columns);
        $live=null; foreach ($indexes as $index) if ($index['name']===($r['name']??'')) $live=$index;
        if (!$live || index_snapshot($live)!==index_snapshot($r['originalIndex']??null)) throw new Exception('This index changed or was removed. Refresh before trying again.');
        if (!$live['removable']) throw new Exception($live['reason']);
        $db->exec('DROP INDEX ' . ident($live['name']) . " ON $qt"); return ['message'=>'Index removed. A database backup was saved first.'];
    }
    if ($op === 'rename_table') { $db->exec("RENAME TABLE $qt TO " . ident($r['name'] ?? '')); return ['message'=>'Table renamed.']; }
    if ($op === 'drop_table') { $db->exec("DROP TABLE $qt"); return ['message'=>'Table deleted. A database backup was saved first.']; }
    if ($op === 'add_column' || $op === 'change_column') {
        $c=$r['column'] ?? []; $definition=column_sql($db,$c);
        if ($op === 'change_column') {
            $old=$r['oldName'] ?? ''; if (!isset($map[$old])) throw new Exception('The original column no longer exists.');
            if ($map[$old]['generated']) throw new Exception('Use the query editor to change generated columns.');
            if (preg_match('/on update|invisible|zerofill/i',$map[$old]['type'] . ' ' . $map[$old]['extra']) || (stripos($map[$old]['extra'],'DEFAULT_GENERATED')!==false && !preg_match('/^current_timestamp(?:\(\d*\))?$/i',$map[$old]['defaultValue'] ?? ''))) throw new Exception('Use SQL to preserve this advanced column definition.');
            // CHANGE COLUMN would otherwise silently remove comments and custom text collation.
            if ($map[$old]['collation'] && in_array(strtoupper($c['type']),['CHAR','VARCHAR','TEXT','LONGTEXT'],true)) {
                $collation=$map[$old]['collation']; if (!preg_match('/^[a-zA-Z0-9_]+$/',$collation)) throw new Exception('Unsupported collation. Use SQL to edit this column.');
                $definition.=' COLLATE ' . $collation;
            }
            $definition.=' COMMENT ' . $db->quote($map[$old]['comment']);
            $db->exec("ALTER TABLE $qt CHANGE COLUMN " . ident($old) . " $definition");
        } else { $db->exec("ALTER TABLE $qt ADD COLUMN $definition" . (!empty($c['primary']) ? ', ADD PRIMARY KEY (' . ident($c['name']) . ')' : '')); }
        return ['message'=>'Column saved.'];
    }
    if ($op === 'drop_column') { $db->exec("ALTER TABLE $qt DROP COLUMN " . ident($r['name'] ?? '')); return ['message'=>'Column deleted. A database backup was saved first.']; }
    if (!in_array($op,['insert','update','delete'],true)) throw new Exception('Unknown database operation.');
    $values=$r['values'] ?? []; if (!is_array($values)) throw new Exception('Invalid row values.');
    // valueFiles is supplied only by the native backend, from private temporary
    // files it created. It is never accepted as a renderer-supplied path.
    foreach (($r['valueFiles']??[]) as $name=>$path) {
        if (array_key_exists($name,$values)) throw new Exception('Duplicate row value.');
        $value=file_get_contents($path); if ($value===false) throw new Exception('Could not read the changed value. Retry saving.');
        $values[$name]=$value;
    }
    foreach ($values as $name=>$value) { if (!isset($map[$name]) || $map[$name]['generated'] || $map[$name]['binary']) throw new Exception('This column is read-only.'); if ($value !== null && !is_string($value)) throw new Exception('Row values must be text or SQL NULL.'); }
    if ($op === 'insert') {
        $sql="INSERT INTO $qt (" . implode(',',array_map('ident',array_keys($values))) . ') VALUES (' . implode(',',array_fill(0,count($values),'?')) . ')';
        $s=$db->prepare($sql); $s->execute(array_values($values)); return ['message'=>'Row inserted.'];
    }
    [$predicate,$args]=row_locator($key,$r);
    $version=row_version($schema,$table,$columns,$key);
    $select=[$version];
    if (!isset($r['rowRef'])) foreach ($columns as $c) $select[]=display_value($c);
    $db->beginTransaction();
    try {
        // The unwrapped unique-key predicate lets InnoDB lock only this row.
        // A second metadata read, while the table metadata lock is held, rejects
        // schema/index changes that raced the initial inspection.
        $found=rows($db,'SELECT ' . implode(',',$select) . " FROM $qt WHERE $predicate LIMIT 2 FOR UPDATE",$args);
        if (count($found)!==1 || table_columns($db,$schema,$table)!==$columns || stable_key($db,$schema,$table,$columns)!==$key) throw new Exception('This row or table changed. Refresh before saving.');
        $live=array_values($found[0]); $expected=$r['rowRef']['version']??$live[0];
        if (!hash_equals($live[0],$expected)) throw new Exception('This row changed or was deleted. Refresh before saving.');
        if (!isset($r['rowRef'])) {
            $original=$r['original']??[];
            foreach ($columns as $i=>$c) if (!array_key_exists($c['name'],$original) || $original[$c['name']]!==$live[$i+1]) throw new Exception('This row changed or was deleted. Refresh before saving.');
        }
        // Keep the fingerprint in the write as well: nontransactional engines
        // cannot retain a row lock between the read and the mutation.
        $where="$predicate AND $version=?"; $writeArgs=[...$args,$expected];
        if ($op==='delete') { $s=$db->prepare("DELETE FROM $qt WHERE $where LIMIT 1"); $s->execute($writeArgs); }
        elseif ($values) { $s=$db->prepare("UPDATE $qt SET " . implode(',',array_map(fn($name)=>ident($name).'=?',array_keys($values))) . " WHERE $where LIMIT 1"); $s->execute([...array_values($values),...$writeArgs]); }
        if (($op==='delete' || $values) && $s->rowCount()!==1) throw new Exception('This row changed or was deleted. Refresh before saving.');
        $db->commit();
    } catch (Throwable $e) { if ($db->inTransaction()) $db->rollBack(); throw $e; }
    return ['message'=>$op==='delete'?'Row deleted.':'Row saved.'];
}
try {
    if (!extension_loaded('pdo_mysql')) throw new Exception('The bundled PHP MySQL driver is unavailable. Check the PHP log and the selected runtime before retrying.');
    $input=json_decode(stream_get_contents(STDIN),true,512,JSON_THROW_ON_ERROR);
    // Forms need matched rows for no-op optimistic saves. SQL feedback instead
    // reports changed rows, so an unchanged UPDATE accurately returns zero.
    $foundRows=($input['request']['op'] ?? '') !== 'query';
    $connect=static fn($user,$pass)=>new PDO('mysql:host=127.0.0.1;port=' . (int)$input['port'] . ';charset=utf8mb4',$user,$pass,[PDO::ATTR_ERRMODE=>PDO::ERRMODE_EXCEPTION,PDO::ATTR_STRINGIFY_FETCHES=>true,PDO::ATTR_EMULATE_PREPARES=>false,PDO::MYSQL_ATTR_MULTI_STATEMENTS=>true,PDO::MYSQL_ATTR_FOUND_ROWS=>$foundRows,PDO::ATTR_TIMEOUT=>3]);
    $db=$connect('root',$input['password']);
    $request=$input['request']; $operation=$request['op']??'';
    if ($operation==='teaching_access') {
        echo json_encode(['result'=>teaching_access($db,($request['retire']??false)===true && ($request['confirmed']??false)===true)]);
        exit;
    }
    $tune = static function($connection) {
        fwrite(STDERR,'FAIRWAY_CONNECTION_ID=' . $connection->query('SELECT CONNECTION_ID()')->fetchColumn() . "\n");
        $connection->exec('SET SESSION innodb_lock_wait_timeout=5');
        $connection->exec('SET SESSION lock_wait_timeout=5');
        $connection->exec('SET SESSION max_execution_time=15000');
    };
    $reader = static function($schema) use ($db,$input,$connect,$tune) {
        $account=project_account($db,$schema,$input['password']);
        $scoped=$connect($account['user'],$account['password']);
        $tune($scoped);
        $scoped->exec('START TRANSACTION READ ONLY');
        return $scoped;
    };
    if (in_array($operation,['project_access','query','rows','cell','insert','update','delete','create_table','rename_table','drop_table','add_column','drop_column','change_column','create_index'],true)) {
        $account=project_account($db,$request['database']??'',$input['password']);
        $db=$connect($account['user'],$account['password']);
        $db->exec('USE '.ident($account['database']));
        if ($operation==='project_access') {
            echo json_encode(['result'=>$account+['port'=>$input['port']]],JSON_THROW_ON_ERROR);
            exit;
        }
    }
    $tune($db);
    if (in_array($operation,['rows','cell'],true)) $db->exec('START TRANSACTION READ ONLY');
    $start=microtime(true);
    $result=$operation==='browse' ? browse($db,$request,$reader) : run_request($db,$request);
    $result['elapsedMs']=(int)((microtime(true)-$start)*1000);
    $json=json_encode(['result'=>$result],JSON_THROW_ON_ERROR);
    if (strlen($json)>8*1024*1024) throw new Exception('The result is too large. Select fewer rows or columns.');
    echo $json;
} catch (Throwable $e) { echo json_encode(['error'=>$e->getMessage()],JSON_INVALID_UTF8_SUBSTITUTE); exit(1); }
