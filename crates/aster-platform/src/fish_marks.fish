if status is-interactive; and not set -q __aster_marks
    set -g __aster_marks 1
    set -g __aster_ran 0

    function __aster_osc7 --on-variable PWD
        printf '\e]7;file://%s%s\a' $hostname (string escape --style=url -- $PWD)
    end

    function __aster_preexec --on-event fish_preexec
        set -g __aster_ran 1
        printf '\e]133;C\a'
    end

    function __aster_postexec --on-event fish_postexec
        set -g __aster_status $status
    end

    function __aster_prompt_start --on-event fish_prompt
        if test $__aster_ran = 1
            printf '\e]133;D;%s\a' $__aster_status
            set -g __aster_ran 0
        end
        printf '\e]133;A;redraw=1\a'
    end

    functions -q fish_prompt; or function fish_prompt; printf '%s> ' (prompt_pwd); end
    functions --copy fish_prompt __aster_user_prompt
    function fish_prompt
        __aster_user_prompt
        printf '\e]133;B\a'
    end

    __aster_osc7
end
