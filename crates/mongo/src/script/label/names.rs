//! Every operator of MongoDB 6 to 8 that only reads, or that only changes the documents an update
//! is about. The lists come from the counters in `serverStatus`. An operator that is missing here
//! makes a command [`NotUnderstood`](datawicket_core::operation::Trait::NotUnderstood).

pub(super) const REPLACES_COLLECTION: &str = "$out";
pub(super) const WRITES_DOCUMENTS: &str = "$merge";
pub(super) const RUNS_JAVASCRIPT: [&str; 3] = ["$accumulator", "$function", "$where"];
pub(super) const DIFFERENT_EACH_TIME: [&str; 3] = ["$createObjectId", "$createUUID", "$rand"];
/// They stand for a part of the document, or for what to do with it.
pub(super) const STEADY_VARIABLES: [&str; 6] =
    ["CURRENT", "DESCEND", "KEEP", "PRUNE", "REMOVE", "ROOT"];
/// The collection may be a view, whose pipeline the server then runs too.
pub(crate) const READS_COLLECTION: [&str; 3] = ["$graphLookup", "$lookup", "$unionWith"];

const STAGES: &str = "
    $addFields $bucket $bucketAuto $changeStream $changeStreamSplitLargeEvent $collStats $count
    $currentOp $densify $documents $facet $fill $geoNear $group $indexStats $limit
    $listCachedAndActiveUsers $listCatalog $listClusterCatalog $listLocalSessions
    $listSampledQueries $listSearchIndexes $listSessions $match $planCacheStats $project
    $querySettings $queryStats $rankFusion $redact $replaceRoot $replaceWith $sample $score
    $scoreFusion $search $searchBeta $searchMeta $set $setWindowFields $shardedDataDistribution
    $skip $sort $sortByCount $unset $unwind $vectorSearch
";

const EXPRESSIONS: &str = "
    $abs $acos $acosh $add $allElementsTrue $and $anyElementTrue $arrayElemAt $arrayToObject $asin
    $asinh $atan $atan2 $atanh $avg $binarySize $bitAnd $bitNot $bitOr $bitXor $bottom $bottomN
    $bsonSize $ceil $cmp $concat $concatArrays $cond $const $convert $cos $cosh $createObjectId
    $createUUID $currentDate $dateAdd $dateDiff $dateFromParts $dateFromString $dateSubtract
    $dateToParts $dateToString $dateTrunc $dayOfMonth $dayOfWeek $dayOfYear $degreesToRadians
    $deserializeEJSON $divide $eq $exp $expr $filter $first $firstN $floor $getField $gt $gte $hash
    $hexHash $hour $ifNull $in $indexOfArray $indexOfBytes $indexOfCP $isArray $isNumber
    $isoDayOfWeek $isoWeek $isoWeekYear $last $lastN $let $literal $ln $log $log10 $lt $lte $ltrim
    $map $max $maxN $median $mergeObjects $meta $millisecond $min $minN $minute $mod $month
    $multiply $ne $not $objectToArray $or $percentile $pow $radiansToDegrees $rand $range $reduce
    $regexFind $regexFindAll $regexMatch $replaceAll $replaceOne $reverseArray $round $rtrim
    $second $serializeEJSON $setDifference $setEquals $setField $setIntersection $setIsSubset
    $setUnion $sigmoid $similarityCosine $similarityDotProduct $similarityEuclidean $sin $sinh $size
    $slice $sortArray $split $sqrt $stdDevPop $stdDevSamp $strLenBytes $strLenCP $strcasecmp
    $substr $substrBytes $substrCP $subtract $subtype $sum $switch $tan $tanh $toArray $toBool
    $toDate $toDecimal $toDouble $toHashedIndexKey $toInt $toLong $toLower $toObject $toObjectId
    $toString $toUUID $toUpper $top $topN $trim $trunc $tsIncrement $tsSecond $type $unsetField
    $week $year $zip
";

const ACCUMULATORS: &str = "
    $addToSet $covariancePop $covarianceSamp $denseRank $derivative $documentNumber $expMovingAvg
    $integral $linearFill $locf $minMaxScaler $push $rank $shift
";

const CONDITIONS: &str = "
    $all $alwaysFalse $alwaysTrue $bitsAllClear $bitsAllSet $bitsAnyClear $bitsAnySet $comment
    $elemMatch $exists $geoIntersects $geoWithin $jsonSchema $near $nearSphere $nin $nor $regex
    $sampleRate $text
";

/// Written inside a condition, a sort order or a hint. The server does not count these.
const PARTS_OF_CONDITIONS: &str = "
    $box $caseSensitive $center $centerSphere $diacriticSensitive $geometry $language $maxDistance
    $minDistance $natural $options $polygon $uniqueDocs
";

const UPDATES: &str = "
    $bit $each $inc $mul $pop $position $pull $pullAll $rename $setOnInsert
";

/// The fields of a reference to another document.
const REFERENCES: &str = "$db $id $ref";

const HARMLESS: [&str; 7] = [
    STAGES,
    EXPRESSIONS,
    ACCUMULATORS,
    CONDITIONS,
    PARTS_OF_CONDITIONS,
    UPDATES,
    REFERENCES,
];

pub(super) fn is_harmless(operator: &str) -> bool {
    harmless().any(|name| name == operator)
}

fn harmless() -> impl Iterator<Item = &'static str> {
    HARMLESS.iter().flat_map(|names| names.split_whitespace())
}

/// Every operator that a command can hold without being a mystery. Some can be here twice.
pub fn known_operators() -> impl Iterator<Item = &'static str> {
    harmless()
        .chain([REPLACES_COLLECTION, WRITES_DOCUMENTS])
        .chain(RUNS_JAVASCRIPT)
        .chain(READS_COLLECTION)
}
