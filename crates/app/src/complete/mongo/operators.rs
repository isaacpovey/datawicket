//! Which operators fit where, the ones that people use most first.

pub const FILTER: &str = "$or $and $nor $expr $text $where $jsonSchema $sampleRate $comment";

/// About the documents in an array, both for `$elemMatch` and for `$pull`.
pub const ITEM_FILTER: &str = "$or $and $nor $comment";

pub const CONDITION: &str = "
    $eq $ne $gt $gte $lt $lte $in $nin $exists $regex $options $not $type $all $elemMatch $size
    $mod $geoWithin $geoIntersects $near $nearSphere $bitsAllSet $bitsAnySet $bitsAllClear
    $bitsAnyClear
";

pub const UPDATE: &str = "
    $set $unset $inc $push $pull $addToSet $setOnInsert $min $max $mul $rename $currentDate $pop
    $pullAll $bit
";

/// Around what is added to an array.
pub const ADDED: &str = "$each $position $slice $sort";

pub const STAGE: &str = "
    $match $group $project $sort $limit $lookup $unwind $addFields $set $unset $count $skip $facet
    $sortByCount $replaceRoot $replaceWith $sample $bucket $bucketAuto $unionWith $graphLookup
    $setWindowFields $densify $fill $geoNear $redact $merge $out $search $searchMeta $vectorSearch
    $rankFusion $scoreFusion $score $documents $collStats $indexStats $planCacheStats $currentOp
    $changeStream $changeStreamSplitLargeEvent $listLocalSessions $listSessions
    $listSampledQueries $listSearchIndexes $listCatalog $listClusterCatalog
    $listCachedAndActiveUsers $shardedDataDistribution $querySettings $queryStats
";

/// The stages that an update can have.
pub const UPDATE_STAGE: &str = "$set $unset $addFields $project $replaceRoot $replaceWith";

pub const ACCUMULATOR: &str = "
    $sum $avg $min $max $first $last $push $addToSet $count $mergeObjects $median $percentile
    $stdDevPop $stdDevSamp $firstN $lastN $minN $maxN $top $topN $bottom $bottomN $accumulator
";

pub const EXPRESSION: &str = "
    $cond $ifNull $eq $ne $gt $gte $lt $lte $and $or $not $in $add $subtract $multiply $divide
    $sum $avg $min $max $size $first $last $concat $toString $toDate $toInt $toLong $toDouble
    $toDecimal $toObjectId $toBool $dateToString $dateTrunc $dateDiff $dateAdd $dateSubtract
    $filter $map $reduce $arrayElemAt $mergeObjects $literal $switch $cmp $abs $ceil $floor $round
    $trunc $mod $pow $sqrt $exp $ln $log $log10 $rand $sin $cos $tan $asin $acos $atan $atan2 $sinh
    $cosh $tanh $asinh $acosh $atanh $degreesToRadians $radiansToDegrees $sigmoid $slice
    $concatArrays $isArray $range $reverseArray $sortArray $indexOfArray $zip $arrayToObject
    $objectToArray $firstN $lastN $minN $maxN $median $percentile $stdDevPop $stdDevSamp
    $allElementsTrue $anyElementTrue $setDifference $setEquals $setIntersection $setIsSubset
    $setUnion $getField $setField $unsetField $let $meta $type $convert $isNumber $toLower
    $toUpper $trim $ltrim $rtrim $split $substr $substrBytes $substrCP $strLenBytes $strLenCP
    $strcasecmp $indexOfBytes $indexOfCP $regexFind $regexFindAll $regexMatch $replaceOne
    $replaceAll $year $month $week $dayOfMonth $dayOfWeek $dayOfYear $hour $minute $second
    $millisecond $isoWeek $isoWeekYear $isoDayOfWeek $dateFromParts $dateToParts $dateFromString
    $bitAnd $bitOr $bitXor $bitNot $binarySize $bsonSize $hash $hexHash $createObjectId
    $createUUID $toUUID $toArray $toObject $toHashedIndexKey $serializeEJSON $deserializeEJSON
    $similarityCosine $similarityDotProduct $similarityEuclidean $subtype $tsSecond $tsIncrement
    $function
";

pub const LOOKUP: &str = "from localField foreignField as let pipeline";
pub const UNWIND: &str = "path preserveNullAndEmptyArrays includeArrayIndex";
