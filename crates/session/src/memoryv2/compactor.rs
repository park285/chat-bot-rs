use super::memtypes::Turn;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompactPrefix {
    pub turns: Vec<Turn>,
    pub replay: i64,
}

#[derive(Clone, Copy)]
struct ExchangeGroup {
    start: usize,
    end: usize,
    tokens: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrefixTargets {
    pub tail_exchanges: i64,
    pub tail_tokens: i64,
    pub min_replay: i64,
    pub max_replay: i64,
}

pub fn choose_prefix_to_compact(recent: &[Turn], targets: PrefixTargets) -> CompactPrefix {
    let groups = group_turns_by_exchange(recent);
    let Some(first_group) = groups.first().copied() else {
        return CompactPrefix::default();
    };
    let tail_start = find_tail_start_group(&groups, targets.tail_exchanges, targets.tail_tokens);
    let keep_index = groups
        .get(tail_start)
        .map_or(recent.len(), |group| group.start);
    let prefix = &recent[..keep_index];
    let replay = sum_replay_tokens(prefix);
    if replay < targets.min_replay {
        return CompactPrefix::default();
    }
    let trimmed = trim_prefix_groups_to_max(prefix, replay, targets.max_replay);
    let first_group_exceeds = first_group.tokens > targets.max_replay;
    if trimmed.is_empty() && !prefix.is_empty() && first_group_exceeds {
        return CompactPrefix {
            turns: recent[first_group.start..first_group.end].to_vec(),
            replay: first_group.tokens,
        };
    }
    CompactPrefix {
        turns: trimmed.to_vec(),
        replay: sum_replay_tokens(trimmed),
    }
}

fn find_tail_start_group(groups: &[ExchangeGroup], tail_exchanges: i64, tail_tokens: i64) -> usize {
    let keep = normalize_keep_groups(tail_exchanges, groups.len());
    let mut start = groups.len() - keep;
    let mut tokens = groups[start..]
        .iter()
        .fold(0_i64, |sum, group| sum.wrapping_add(group.tokens));
    while start < groups.len() && tokens > tail_tokens {
        tokens = tokens.wrapping_sub(groups[start].tokens);
        start += 1;
    }
    start
}

fn normalize_keep_groups(tail_exchanges: i64, total_groups: usize) -> usize {
    if tail_exchanges <= 0 {
        return 1;
    }
    usize::try_from(tail_exchanges).map_or(total_groups, |keep| keep.min(total_groups))
}

fn trim_prefix_groups_to_max(prefix: &[Turn], replay: i64, max_replay: i64) -> &[Turn] {
    let mut groups = group_turns_by_exchange(prefix);
    let mut end = prefix.len();
    let mut replay = replay;
    while replay > max_replay {
        let Some(last) = groups.pop() else {
            break;
        };
        end = last.start;
        replay = replay.wrapping_sub(last.tokens);
    }
    &prefix[..end]
}

fn sum_replay_tokens(turns: &[Turn]) -> i64 {
    turns
        .iter()
        .fold(0_i64, |sum, turn| sum.wrapping_add(turn.replay_tokens_est))
}

fn group_turns_by_exchange(turns: &[Turn]) -> Vec<ExchangeGroup> {
    let mut groups = Vec::new();
    let Some(first) = turns.first() else {
        return groups;
    };
    let mut current = ExchangeGroup {
        start: 0,
        end: 0,
        tokens: 0,
    };
    let mut exchange_id = first.exchange_id;
    for (index, turn) in turns.iter().enumerate() {
        if turn.exchange_id != exchange_id {
            current.end = index;
            groups.push(current);
            current = ExchangeGroup {
                start: index,
                end: index,
                tokens: 0,
            };
            exchange_id = turn.exchange_id;
        }
        current.tokens = current.tokens.wrapping_add(turn.replay_tokens_est);
    }
    current.end = turns.len();
    groups.push(current);
    groups
}
