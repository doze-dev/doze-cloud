//! The Regions of the S3 model's location constraints are the ones `aws_core::regions` lists: the model is where a new Region
//! first shows, so this test says when the table needs a line.

#[cfg(test)]
mod tests {
    use aws_model_s3::keys::CreateBucketConfiguration;
    use aws_model_s3::tables::TABLES;

    #[test]
    fn the_region_table_is_the_models_location_constraints() {
        let set = TABLES
            .member(CreateBucketConfiguration::LOCATION_CONSTRAINT.member())
            .and_then(|m| TABLES.cons(m.cons))
            .map_or(0, |c| c.enum_set);
        // Every Region but `us-east-1`, which has no constraint, and the legacy `EU`.
        let mut model: Vec<&str> = TABLES
            .enum_values(set)
            .into_iter()
            .filter(|r| r.contains('-'))
            .chain(["us-east-1"])
            .collect();
        model.sort_unstable();
        let mut table: Vec<&str> = aws_core::regions::ALL.iter().map(|r| r.code).collect();
        table.sort_unstable();
        assert_eq!(model, table);
    }
}
