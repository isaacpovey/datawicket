use std::ptr;

use core_foundation::{
    ConcreteCFType,
    array::CFArray,
    base::{CFType, OSStatus, TCFType},
    data::CFData,
    dictionary::{CFDictionary, CFDictionaryRef},
    string::{CFString, CFStringCreateExternalRepresentation, CFStringRef, kCFStringEncodingUTF8},
};
use security_framework::{
    certificate::SecCertificate,
    os::macos::code_signing::{Flags, GuestAttributes, SecCode, SecRequirement},
};
use security_framework_sys::{
    certificate::{SecCertificateCopyValues, kSecPropertyKeyLabel, kSecPropertyKeyValue},
    code_signing::{SecCSFlags, SecStaticCodeRef},
};

use super::AuditToken;

const SIGNING_INFORMATION: SecCSFlags = 1 << 1;
const ANY_CODE: &str = "always";
/// The number that X.500 gives to an organisation's name.
const ORGANISATION: &str = "2.5.4.10";

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    static kSecCodeInfoCertificates: CFStringRef;
    static kSecCodeInfoIdentifier: CFStringRef;
    static kSecCodeInfoTeamIdentifier: CFStringRef;
    static kSecCodeInfoUnique: CFStringRef;
    static kSecOIDX509V1SubjectName: CFStringRef;

    fn SecCodeCopySigningInformation(
        code: SecStaticCodeRef,
        flags: SecCSFlags,
        information: *mut CFDictionaryRef,
    ) -> OSStatus;
}

/// What a signature says about itself. Proves nothing until a requirement is met.
pub struct Signature {
    pub identifier: String,
    pub team: Option<String>,
    pub code_hash: Vec<u8>,
    pub organisation: Option<String>,
}

/// These look at the code that is running now and compare it with the file it came from.
/// Each one starts afresh, so macOS cannot reuse the result of an earlier and weaker check.
impl AuditToken {
    /// Whether the code is intact and meets `requirement`, which is written in Apple's code
    /// signing requirement language.
    pub fn meets(self, requirement: &str) -> bool {
        self.checked_code(Check {
            requirement,
            flags: Flags::NONE,
        })
        .is_some()
    }

    /// The same, and Apple has not revoked the certificate. macOS asks Apple the first time it
    /// sees a certificate, which takes 100 to 300 ms, and then remembers the answer.
    pub fn meets_unrevoked(self, requirement: &str) -> bool {
        self.checked_code(Check {
            requirement,
            flags: Flags::ENFORCE_REVOCATION_CHECKS,
        })
        .is_some()
    }

    /// `None` unless the code is intact.
    pub fn signature(self) -> Option<Signature> {
        let code = self.checked_code(Check {
            requirement: ANY_CODE,
            flags: Flags::NONE,
        })?;
        let details = signing_details(&code)?;
        Some(Signature {
            identifier: details.find_text(Detail::Identifier)?,
            team: details.find_text(Detail::Team),
            code_hash: details.find::<CFData>(Detail::CodeHash)?.to_vec(),
            organisation: details
                .leaf_certificate()
                .and_then(|certificate| organisation(&certificate)),
        })
    }

    fn checked_code(self, check: Check<'_>) -> Option<SecCode> {
        let bytes: Vec<u8> = self.0.iter().flat_map(|word| word.to_ne_bytes()).collect();
        let token = CFData::from_buffer(&bytes);
        let mut attributes = GuestAttributes::new();
        attributes.set_audit_token(token.as_concrete_TypeRef());
        let code = SecCode::copy_guest_with_attribues(None, &attributes, Flags::NONE).ok()?;
        let requirement = check.requirement.parse::<SecRequirement>().ok()?;
        code.check_validity(check.flags, &requirement).ok()?;
        Some(code)
    }
}

#[derive(Clone, Copy)]
struct Check<'a> {
    requirement: &'a str,
    flags: Flags,
}

fn signing_details(code: &SecCode) -> Option<Details> {
    let mut details = ptr::null();
    // SAFETY: macOS documents that running code is accepted here too, and `details` has room
    // for the one reference that is written.
    let status = unsafe {
        SecCodeCopySigningInformation(
            code.as_concrete_TypeRef().cast(),
            SIGNING_INFORMATION,
            &raw mut details,
        )
    };
    if status != 0 || details.is_null() {
        return None;
    }
    // SAFETY: a "copy" function leaves us one reference to release, and the keys of this
    // dictionary are strings.
    Some(Details(unsafe {
        CFDictionary::wrap_under_create_rule(details)
    }))
}

/// The organisation in the certificate's subject. macOS lists the subject as one entry for each
/// of its parts, labelled with the part's number.
fn organisation(certificate: &SecCertificate) -> Option<String> {
    let only_the_subject = CFArray::from_CFTypes(&[Detail::Subject.key()]);
    // SAFETY: the certificate and the keys live until this returns, and no error is asked for.
    let values = unsafe {
        SecCertificateCopyValues(
            certificate.as_concrete_TypeRef(),
            only_the_subject.as_concrete_TypeRef(),
            ptr::null_mut(),
        )
    };
    if values.is_null() {
        return None;
    }
    // SAFETY: a "copy" function leaves us one reference to release, and the keys of this
    // dictionary are strings.
    let values = Details(unsafe { CFDictionary::wrap_under_create_rule(values) });
    let subject = values.find_details(Detail::Subject)?;
    objects(&subject.find(Detail::Value)?)
        .filter_map(Details::from_object)
        .find(|part| part.find_text(Detail::Label).as_deref() == Some(ORGANISATION))?
        .find_text(Detail::Value)
}

/// For arrays that macOS made, which hold only Core Foundation objects.
fn objects(array: &CFArray) -> impl Iterator<Item = CFType> {
    array.iter().map(|object| {
        // SAFETY: a live object, because `array` holds a reference to it until this adds one.
        unsafe { CFType::wrap_under_get_rule(*object) }
    })
}

/// What macOS says about code or a certificate.
struct Details(CFDictionary<CFString, CFType>);

impl Details {
    fn from_object(object: CFType) -> Option<Self> {
        let dictionary = object.downcast_into::<CFDictionary>()?;
        // SAFETY: macOS describes certificates with dictionaries that have strings as keys.
        Some(Self(unsafe {
            CFDictionary::wrap_under_get_rule(dictionary.as_concrete_TypeRef())
        }))
    }

    fn find_details(&self, detail: Detail) -> Option<Self> {
        Self::from_object(self.0.find(detail.key())?.clone())
    }

    /// `None` also for text that is not valid Unicode, where `CFString::to_string` panics.
    fn find_text(&self, detail: Detail) -> Option<String> {
        let text = self.find::<CFString>(detail)?;
        // SAFETY: `text` lives until this returns, and no allocator means the usual one.
        let bytes = unsafe {
            CFStringCreateExternalRepresentation(
                ptr::null(),
                text.as_concrete_TypeRef(),
                kCFStringEncodingUTF8,
                0,
            )
        };
        if bytes.is_null() {
            return None;
        }
        // SAFETY: a "create" function leaves us one reference to release.
        let bytes = unsafe { CFData::wrap_under_create_rule(bytes) };
        String::from_utf8(bytes.to_vec()).ok()
    }

    fn find<T: ConcreteCFType>(&self, detail: Detail) -> Option<T> {
        self.0.find(detail.key())?.downcast()
    }

    fn leaf_certificate(&self) -> Option<SecCertificate> {
        let chain = self.find(Detail::Certificates)?;
        objects(&chain).next()?.downcast_into()
    }
}

#[derive(Clone, Copy)]
enum Detail {
    Certificates,
    CodeHash,
    Identifier,
    Label,
    Subject,
    Team,
    Value,
}

impl Detail {
    fn key(self) -> CFString {
        let key = match self {
            // SAFETY: a constant that macOS sets before `main`.
            Self::Certificates => unsafe { kSecCodeInfoCertificates },
            // SAFETY: a constant that macOS sets before `main`.
            Self::CodeHash => unsafe { kSecCodeInfoUnique },
            // SAFETY: a constant that macOS sets before `main`.
            Self::Identifier => unsafe { kSecCodeInfoIdentifier },
            // SAFETY: a constant that macOS sets before `main`.
            Self::Label => unsafe { kSecPropertyKeyLabel },
            // SAFETY: a constant that macOS sets before `main`.
            Self::Subject => unsafe { kSecOIDX509V1SubjectName },
            // SAFETY: a constant that macOS sets before `main`.
            Self::Value => unsafe { kSecPropertyKeyValue },
            // SAFETY: a constant that macOS sets before `main`.
            Self::Team => unsafe { kSecCodeInfoTeamIdentifier },
        };
        // SAFETY: each of these is a string that is never freed. This adds a reference and
        // releases it again.
        unsafe { CFString::wrap_under_get_rule(key) }
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    /// Signed by itself with a key that is thrown away.
    fn certificate(subject: &str) -> SecCertificate {
        let folder = tempfile::tempdir().unwrap();
        let made = Command::new("/usr/bin/openssl")
            .args([
                "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-outform", "DER",
            ])
            .args(["-subj", subject, "-keyout", "/dev/null", "-out"])
            .arg(folder.path().join("certificate"))
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        SecCertificate::from_der(&std::fs::read(folder.path().join("certificate")).unwrap())
            .unwrap()
    }

    #[test]
    fn the_organisation_comes_from_the_certificate_subject() {
        for (subject, expected) in [
            (
                "/CN=Someone (ABCDE12345)/O=Example, Inc./OU=ABCDE12345",
                Some("Example, Inc."),
            ),
            ("/CN=Developer ID Application: Example (ABCDE12345)", None),
            ("/", None),
        ] {
            let found = organisation(&certificate(subject));
            assert_eq!(found.as_deref(), expected, "{subject}");
        }
    }

    #[test]
    fn an_organisation_that_is_not_unicode_is_left_out() {
        // The same eight bytes as UTF-16 text, which starts with half of a pair.
        let (as_utf8, as_utf16) = (b"\x0c\x08Unpaired", b"\x1e\x08\xd8\x00paired");
        let mut der = certificate("/O=Unpaired").to_der();
        // The first one is the issuer.
        let subject = der
            .windows(as_utf8.len())
            .rposition(|bytes| bytes == as_utf8)
            .unwrap();
        der[subject..][..as_utf16.len()].copy_from_slice(as_utf16);
        let certificate = SecCertificate::from_der(&der).unwrap();
        assert_eq!(organisation(&certificate), None);
    }
}
