//! The four categories the app shows and the kinds of email (RF06, P7).

use serde::Deserialize;

/// The four categories the app shows (RF06).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Category {
    /// Importante.
    Importante,
    /// Vale uma olhada. Where everything doubtful goes (RN01).
    ValeUmaOlhada,
    /// Promoções e avisos.
    PromocoesEAvisos,
    /// Perigosos.
    Perigosos,
}

impl Category {
    /// Every category, in the order the app shows them.
    pub const ALL: [Self; 4] = [
        Self::Importante,
        Self::ValeUmaOlhada,
        Self::PromocoesEAvisos,
        Self::Perigosos,
    ];

    /// The name used in the answer's JSON.
    pub const fn code(self) -> &'static str {
        match self {
            Self::Importante => "importante",
            Self::ValeUmaOlhada => "vale-uma-olhada",
            Self::PromocoesEAvisos => "promocoes-e-avisos",
            Self::Perigosos => "perigosos",
        }
    }

    /// The category of a code, as [`code`](Self::code) writes it.
    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|category| category.code() == code)
    }
}

/// What kind of email it is, so onboarding choices can become rules about
/// kinds (P7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EmailKind {
    /// Payments, bills, invoices, bank slips.
    Dinheiro,
    /// Access codes, account alerts, domains.
    ContaESeguranca,
    /// Signed or sent documents.
    Documentos,
    /// The person's own projects.
    MeusProjetos,
    /// Something about the person, such as profile views.
    InteressePessoal,
    /// Offers and discounts.
    Promocao,
    /// Newsletters and generic notices.
    Newsletter,
    /// Job alerts and job market content.
    Vagas,
    /// Social network notifications.
    RedeSocial,
    /// Product news and event invites.
    NovidadesDeProduto,
    /// A scam or phishing attempt.
    Golpe,
    /// Anything else.
    Outro,
}

impl EmailKind {
    /// Every kind.
    pub const ALL: [Self; 12] = [
        Self::Dinheiro,
        Self::ContaESeguranca,
        Self::Documentos,
        Self::MeusProjetos,
        Self::InteressePessoal,
        Self::Promocao,
        Self::Newsletter,
        Self::Vagas,
        Self::RedeSocial,
        Self::NovidadesDeProduto,
        Self::Golpe,
        Self::Outro,
    ];

    /// The name used in the answer's JSON.
    pub const fn code(self) -> &'static str {
        match self {
            Self::Dinheiro => "dinheiro",
            Self::ContaESeguranca => "conta-e-seguranca",
            Self::Documentos => "documentos",
            Self::MeusProjetos => "meus-projetos",
            Self::InteressePessoal => "interesse-pessoal",
            Self::Promocao => "promocao",
            Self::Newsletter => "newsletter",
            Self::Vagas => "vagas",
            Self::RedeSocial => "rede-social",
            Self::NovidadesDeProduto => "novidades-de-produto",
            Self::Golpe => "golpe",
            Self::Outro => "outro",
        }
    }

    /// The kind of a code, as [`code`](Self::code) writes it.
    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.code() == code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Both {
        category: Category,
        kind: EmailKind,
    }

    #[test]
    fn every_code_reads_back_as_itself() {
        for category in Category::ALL {
            for kind in EmailKind::ALL {
                let json = format!(
                    r#"{{"category":"{}","kind":"{}"}}"#,
                    category.code(),
                    kind.code()
                );
                let both: Both = serde_json::from_str(&json).expect("the codes are read");
                assert_eq!(both.category, category);
                assert_eq!(both.kind, kind);
            }
        }
    }

    #[test]
    fn a_category_reads_back_from_its_code() {
        for category in Category::ALL {
            assert_eq!(Category::from_code(category.code()), Some(category));
        }
        assert_eq!(Category::from_code("urgente"), None);
    }

    #[test]
    fn a_kind_reads_back_from_its_code() {
        for kind in EmailKind::ALL {
            assert_eq!(EmailKind::from_code(kind.code()), Some(kind));
        }
        assert_eq!(EmailKind::from_code("boleto"), None);
    }

    #[test]
    fn an_unknown_category_is_refused() {
        let result = serde_json::from_str::<Both>(r#"{"category":"urgente","kind":"outro"}"#);
        assert!(result.is_err());
    }
}
