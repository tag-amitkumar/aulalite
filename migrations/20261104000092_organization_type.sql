-- migrations/20261104000092_organization_type.sql
--
-- Organizations record what kind of institution they are. Shown on the
-- organization dashboard and editable by organization administrators in the
-- workspace settings; the operator CLI sets it when registering an
-- organization. Existing workspaces default to an educational institution.

ALTER TABLE tenants
    ADD COLUMN organization_type TEXT NOT NULL DEFAULT 'educational_institution'
    CHECK (organization_type IN (
        'educational_institution',
        'coaching_centre',
        'independent_tutor',
        'other'
    ));
