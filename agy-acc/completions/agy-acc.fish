complete -c agy-acc -f
complete -c agy-acc -n '__fish_use_subcommand' -a 'status ls backup new logout switch use rename delete help'
complete -c agy-acc -s y -l yes -d 'Skip confirmation prompts'
complete -c agy-acc -n '__fish_seen_subcommand_from switch use sw delete rm remove rename mv' -a '(for d in ~/.local/share/agy-accounts/*/; test -d "$d"; and basename "$d"; end 2>/dev/null)'
