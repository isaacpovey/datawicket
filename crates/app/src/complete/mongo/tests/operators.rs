use std::collections::BTreeSet;

use datawicket_mongo::known_operators;

use crate::complete::mongo::operators::{
    ACCUMULATOR, ADDED, CONDITION, EXPRESSION, FILTER, STAGE, UPDATE, UPDATE_STAGE,
};

/// Parts of other operators, old names, and what only works in places that nothing is suggested
/// for.
const NOT_SUGGESTED: &str = "
    $alwaysFalse $alwaysTrue $box $caseSensitive $center $centerSphere $const $covariancePop
    $covarianceSamp $db $denseRank $derivative $diacriticSensitive $documentNumber $expMovingAvg
    $geometry $id $integral $language $linearFill $locf $maxDistance $minDistance $minMaxScaler
    $natural $polygon $rank $ref $searchBeta $shift $uniqueDocs
";

/// A script that uses an operator nobody knows counts as risky, so none of those is suggested.
#[test]
fn every_operator_is_one_that_scripts_know() {
    let lists = [
        FILTER,
        CONDITION,
        UPDATE,
        ADDED,
        STAGE,
        UPDATE_STAGE,
        ACCUMULATOR,
        EXPRESSION,
        NOT_SUGGESTED,
    ];
    let ours: BTreeSet<_> = lists.iter().flat_map(|it| it.split_whitespace()).collect();
    assert_eq!(ours, known_operators().collect());
    for list in lists {
        let names: Vec<_> = list.split_whitespace().collect();
        let different: BTreeSet<_> = names.iter().collect();
        assert_eq!(names.len(), different.len());
    }
}
