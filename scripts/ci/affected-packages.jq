def feature_requests:
  INDEX(.packages[] | . as $parent | .dependencies[]
    | select(.path and .kind != "dev" and (.features != [] or $parent.features != {}))
    | .path; .);

def affected($dirs; $dev):
  .workspace_root as $root
  | (if $dev then {} else feature_requests end) as $requested
  | [.packages[]
    | (.manifest_path | rtrimstr("/Cargo.toml")) as $dir
    | ($dev or .features.default or $requested[$dir] or any(.targets[].kind[]; . == "bin")) as $optional
    | {name, dir: $dir, deps: [.dependencies[]
        | select(.path and ($dev or .kind != "dev") and ($optional or (.optional | not)))
        | .path]}
    ] as $members
  | def consumers:
      . as $before
      | reduce $members[] as $pkg (.;
          if .[$pkg.dir] or all($pkg.deps[]; $before[.] == null) then .
          else .[$pkg.dir] = true end)
      | if . == $before then . else consumers end;
  INDEX($dirs[] | $root + "/" + .; .)
  | if length == 0 then error("no Rust packages selected")
    elif (keys - [$members[].dir]) != [] then "all"
    else consumers as $selected
      | [$members[] | select($selected[.dir]) | .name] | sort | join(" ")
    end;
