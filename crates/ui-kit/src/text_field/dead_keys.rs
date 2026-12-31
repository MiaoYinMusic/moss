//! Latin letters made by the spacing accents that Windows sends as dead keys.

pub(super) fn compose(sign: &str, text: &str) -> Option<String> {
    let mut chars = sign.chars();
    let sign = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    let mut chars = text.chars();
    let letter = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    let (plain, accented) = match sign {
        // The quotes of US-International are quotes, too. Only these letters take them, as in
        // Windows, so that "it's" stays what it is.
        '\'' => ("aceiouyACEIOUY", "áçéíóúýÁÇÉÍÓÚÝ"),
        '"' => ("aeiouyAEIOU", "äëïöüÿÄËÏÖÜ"),
        '´' => (
            "acegiklmnoprsuwyzACEGIKLMNOPRSUWYZ",
            "áćéǵíḱĺḿńóṕŕśúẃýźÁĆÉǴÍḰĹḾŃÓṔŔŚÚẂÝŹ",
        ),
        '`' => ("aeinouwyAEINOUWY", "àèìǹòùẁỳÀÈÌǸÒÙẀỲ"),
        '^' => ("aceghijosuwyzACEGHIJOSUWYZ", "âĉêĝĥîĵôŝûŵŷẑÂĈÊĜĤÎĴÔŜÛŴŶẐ"),
        '¨' => ("aehiotuwxyAEHIOUWXY", "äëḧïöẗüẅẍÿÄËḦÏÖÜẄẌŸ"),
        '~' => ("aeinouvyAEINOUVY", "ãẽĩñõũṽỹÃẼĨÑÕŨṼỸ"),
        '¸' => ("cdeghklnrstCDEGHKLNRST", "çḑȩģḩķļņŗşţÇḐȨĢḨĶĻŅŖŞŢ"),
        '˚' | '°' => ("auwyAU", "åůẘẙÅŮ"),
        'ˇ' => (
            "acdeghijklnorstuzACDEGHIKLNORSTUZ",
            "ǎčďěǧȟǐǰǩľňǒřšťǔžǍČĎĚǦȞǏǨĽŇǑŘŠŤǓŽ",
        ),
        '˝' => ("ouOU", "őűŐŰ"),
        '˘' => ("aegiouAEGIOU", "ăĕğĭŏŭĂĔĞĬŎŬ"),
        '¯' => ("aegiouyAEGIOUY", "āēḡīōūȳĀĒḠĪŌŪȲ"),
        '˙' => (
            "abcdefghmnoprstwxyzABCDEFGHIMNOPRSTWXYZ",
            "ȧḃċḋėḟġḣṁṅȯṗṙṡṫẇẋẏż\
             ȦḂĊḊĖḞĠḢİṀṄȮṖṘṠṪẆẊẎŻ",
        ),
        '˛' => ("aeiouAEIOU", "ąęįǫųĄĘĮǪŲ"),
        _ => return None,
    };
    plain
        .chars()
        .zip(accented.chars())
        .find_map(|(base, result)| (base == letter).then(|| result.to_string()))
}

#[cfg(test)]
mod tests {
    use super::compose;

    #[test]
    fn dead_signs_make_latin_letters() {
        for (sign, letter, result) in [
            ("´", "e", "é"),
            ("'", "E", "É"),
            ("'", "c", "ç"),
            ("`", "a", "à"),
            ("^", "i", "î"),
            ("¨", "u", "ü"),
            ("~", "n", "ñ"),
            ("~", "a", "ã"),
            ("¸", "c", "ç"),
            ("°", "a", "å"),
            ("ˇ", "z", "ž"),
            ("˝", "o", "ő"),
        ] {
            assert_eq!(compose(sign, letter).as_deref(), Some(result));
        }
        assert_eq!(compose("´", "x"), None);
        assert_eq!(compose("'", "s"), None);
        assert_eq!(compose("\"", "t"), None);
        assert_eq!(compose("´", "ex"), None);
    }
}
